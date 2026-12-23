//! Database access with plain sqlx.
//!
//! The schema lives in `migrations/*.sql` at the workspace root and is
//! embedded into the binary by [`sqlx::migrate!`]. Add a new migration with
//! `sqlx migrate add -r <name>` (from sqlx-cli) and it is picked up on the
//! next build.

use std::str::FromStr;

use sqlx::{
    migrate::Migrator,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions},
};

pub mod auth;
pub mod groups;
pub mod models;
pub mod repos;
pub mod ssh_keys;
pub mod tokens;

pub type Db = SqlitePool;

pub static MIGRATOR: Migrator = sqlx::migrate!("../../migrations");

/// Opens a pool for `database_url` with foreign keys enforced and runs any
/// pending migrations.
pub async fn connect(database_url: &str) -> anyhow::Result<Db> {
    let options = SqliteConnectOptions::from_str(database_url)?
        .create_if_missing(true)
        .foreign_keys(true)
        // Readers do not wait for a writer, nor the other way round.
        .journal_mode(SqliteJournalMode::Wal);

    // SQLite creates the database file but not the folder it sits in.
    if let Some(parent) = options.get_filename().parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let pool = SqlitePoolOptions::new().connect_with(options).await?;
    MIGRATOR.run(&pool).await?;

    Ok(pool)
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::models::*;
    use super::*;
    use crate::test_util::test_db;

    #[tokio::test]
    async fn migrations_run_and_rows_round_trip() {
        let db = test_db().await;
        let now = Utc::now();

        let repo: Repo = sqlx::query_as(
            "INSERT INTO repo (name, path, remote_url, created_at) VALUES (?, ?, ?, ?) RETURNING *",
        )
        .bind("rip_git")
        .bind("/srv/git/rip_git.git")
        .bind(None::<String>)
        .bind(now)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(repo.name, "rip_git");
        assert_eq!(repo.remote_url, None);
        assert_eq!(repo.created_at, now);

        let user: User = sqlx::query_as(
            r#"INSERT INTO "user" (username, e_mail, created_at, role) VALUES (?, ?, ?, ?) RETURNING *"#,
        )
        .bind("dennis")
        .bind("dennis@example.com")
        .bind(now)
        .bind("admin")
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(user.last_login, None);

        let branch: Branch =
            sqlx::query_as("INSERT INTO branch (repo_id, name) VALUES (?, ?) RETURNING *")
                .bind(repo.id)
                .bind("main")
                .fetch_one(&db)
                .await
                .unwrap();
        assert!(!branch.is_default);

        let issue: Issue = sqlx::query_as(
            "INSERT INTO issue (title, description, status, priority, created_at, updated_at, reporter_id, repo_id)
             VALUES (?, ?, 'open', 'low', ?, ?, ?, ?) RETURNING *",
        )
        .bind("Drop SeaORM")
        .bind("Use plain sqlx")
        .bind(now)
        .bind(now)
        .bind(user.id)
        .bind(repo.id)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(issue.assignee_id, None);

        // ON DELETE CASCADE from repo removes its branches and issues.
        sqlx::query("DELETE FROM repo WHERE id = ?")
            .bind(repo.id)
            .execute(&db)
            .await
            .unwrap();
        let remaining: Vec<Branch> = sqlx::query_as("SELECT * FROM branch")
            .fetch_all(&db)
            .await
            .unwrap();
        assert!(remaining.is_empty());
        let (issues,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM issue")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(issues, 0);
    }

    #[tokio::test]
    async fn repo_names_are_unique_per_owner_ignoring_case() {
        let db = test_db().await;
        let now = Utc::now();
        let mut owners = Vec::new();
        for name in ["ada", "bob"] {
            let user: User = sqlx::query_as(
                r#"INSERT INTO "user" (username, e_mail, created_at, role) VALUES (?, ?, ?, 'user') RETURNING *"#,
            )
            .bind(name)
            .bind(format!("{name}@example.com"))
            .bind(now)
            .fetch_one(&db)
            .await
            .unwrap();
            owners.push(user);
        }
        let insert = |owner: i64, name: &'static str, path: &'static str| {
            sqlx::query_as::<_, Repo>(
                "INSERT INTO repo (owner_id, name, description, visibility, path, created_at)
                 VALUES (?, ?, 'desc', ?, ?, ?) RETURNING *",
            )
            .bind(owner)
            .bind(name)
            .bind(rip_api::Visibility::Private)
            .bind(path)
            .bind(now)
            .fetch_one(&db)
        };

        let repo = insert(owners[0].id, "Site", "/r/ada/Site.git")
            .await
            .unwrap();
        assert_eq!(repo.owner_id, Some(owners[0].id));
        assert_eq!(repo.visibility, rip_api::Visibility::Private);
        assert_eq!(repo.description, "desc");

        // Same owner, name differs only in case: refused.
        assert!(
            insert(owners[0].id, "site", "/r/ada/site.git")
                .await
                .is_err()
        );
        // Another owner may use the name.
        insert(owners[1].id, "site", "/r/bob/site.git")
            .await
            .unwrap();
        // Two rows never share a path.
        assert!(
            insert(owners[1].id, "other", "/r/bob/site.git")
                .await
                .is_err()
        );

        // Columns added later default sensibly, and visibility is checked.
        let legacy: Repo = sqlx::query_as(
            "INSERT INTO repo (name, path, created_at) VALUES ('old', '/r/old.git', ?) RETURNING *",
        )
        .bind(now)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(legacy.owner_id, None);
        assert_eq!(legacy.visibility, rip_api::Visibility::Public);
        assert_eq!(legacy.description, "");
        let bad = sqlx::query(
            "INSERT INTO repo (name, path, created_at, visibility) VALUES ('x', '/r/x.git', ?, 'secret')",
        )
        .bind(now)
        .execute(&db)
        .await;
        assert!(bad.is_err());

        // Deleting the owner deletes their repositories.
        sqlx::query(r#"DELETE FROM "user" WHERE id = ?"#)
            .bind(owners[0].id)
            .execute(&db)
            .await
            .unwrap();
        let (left,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM repo WHERE owner_id = ?")
            .bind(owners[0].id)
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(left, 0);
    }

    #[tokio::test]
    async fn foreign_keys_are_enforced() {
        let db = test_db().await;
        let result = sqlx::query("INSERT INTO branch (repo_id, name) VALUES (?, ?)")
            .bind(999)
            .bind("main")
            .execute(&db)
            .await;
        assert!(result.is_err());
    }

    /// Version of `migrations/20261221000001_commit_per_repo.*.sql`.
    const COMMIT_PER_REPO: i64 = 20261221000001;

    #[tokio::test]
    async fn commit_per_repo_migration_keeps_existing_links() {
        let db = test_db().await;
        // Back to the schema where a commit was keyed by its hash alone.
        MIGRATOR.undo(&db, COMMIT_PER_REPO - 1).await.unwrap();
        let now = Utc::now();
        let script = r#"
            INSERT INTO "user" (id, username, e_mail, created_at, role) VALUES (1, 'ada', 'ada@example.com', ?1, 'user');
            INSERT INTO repo (id, name, path, created_at) VALUES (1, 'a', '/r/a.git', ?1), (2, 'b', '/r/b.git', ?1);
            INSERT INTO commit_meta (hash_id, author, message, timestamp, refs, repo_id)
                VALUES ('c1', 'Ada', 'one', ?1, 'refs/heads/main', 1), ('c2', 'Ada', 'two', ?1, NULL, 1);
            INSERT INTO tag (id, name) VALUES (1, 'v1');
            INSERT INTO commit_tag (tag_id, commit_hash_id) VALUES (1, 'c2');
            INSERT INTO issue (id, title, description, status, priority, created_at, updated_at, reporter_id, repo_id)
                VALUES (1, 't', 'd', 'open', 'low', ?1, ?1, 1, 1);
            INSERT INTO commit_issue (issue_id, commit_hash_id, relation_type) VALUES (1, 'c1', 'fixes');
            INSERT INTO issue_event (id, issue_id, event_type, created_at, commit_hash_id)
                VALUES (7, 1, 'referenced', ?1, 'c1'), (8, 1, 'opened', ?1, NULL);
        "#;
        for statement in script.split(';').filter(|s| !s.trim().is_empty()) {
            sqlx::query(statement).bind(now).execute(&db).await.unwrap();
        }

        MIGRATOR.run(&db).await.unwrap();

        let commits: Vec<CommitMeta> = sqlx::query_as("SELECT * FROM commit_meta ORDER BY hash_id")
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(commits.len(), 2);
        let (c1, c2) = (&commits[0], &commits[1]);
        assert_eq!(
            (c1.hash_id.as_str(), c1.refs.as_deref()),
            ("c1", Some("refs/heads/main"))
        );

        let tags: Vec<CommitTag> = sqlx::query_as("SELECT * FROM commit_tag")
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(
            tags,
            vec![CommitTag {
                tag_id: 1,
                commit_id: c2.id
            }]
        );
        let links: Vec<CommitIssue> = sqlx::query_as("SELECT * FROM commit_issue")
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(
            (links[0].commit_id, links[0].relation_type.as_str()),
            (c1.id, "fixes")
        );
        let events: Vec<IssueEvent> = sqlx::query_as("SELECT * FROM issue_event ORDER BY id")
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(
            events
                .iter()
                .map(|e| (e.id, e.commit_id))
                .collect::<Vec<_>>(),
            vec![(7, Some(c1.id)), (8, None)]
        );

        // The same hash can now be stored for another repository, but not twice for one.
        let insert = |repo_id: i64| {
            sqlx::query("INSERT INTO commit_meta (hash_id, author, message, timestamp, repo_id) VALUES ('c1', 'Ada', 'one', ?, ?)")
                .bind(now)
                .bind(repo_id)
                .execute(&db)
        };
        insert(2).await.unwrap();
        assert!(insert(1).await.is_err());

        // The renamed tables still enforce their foreign keys: deleting a
        // commit cascades to its tag and issue links and clears the event.
        sqlx::query("DELETE FROM commit_meta WHERE id IN (?, ?)")
            .bind(c1.id)
            .bind(c2.id)
            .execute(&db)
            .await
            .unwrap();
        let (tags, links): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM commit_tag), (SELECT COUNT(*) FROM commit_issue)",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!((tags, links), (0, 0));
        let (event_commit,): (Option<i64>,) =
            sqlx::query_as("SELECT commit_id FROM issue_event WHERE id = 7")
                .fetch_one(&db)
                .await
                .unwrap();
        assert_eq!(event_commit, None);
        let bad = sqlx::query("INSERT INTO commit_tag (tag_id, commit_id) VALUES (1, 999)")
            .execute(&db)
            .await;
        assert!(bad.is_err());
    }

    #[tokio::test]
    async fn commit_per_repo_migration_reverts_to_one_row_per_hash() {
        let db = test_db().await;
        let now = Utc::now();
        sqlx::query("INSERT INTO repo (id, name, path, created_at) VALUES (1, 'a', '/r/a.git', ?1), (2, 'b', '/r/b.git', ?1)")
            .bind(now)
            .execute(&db)
            .await
            .unwrap();
        for repo_id in [1, 2] {
            sqlx::query("INSERT INTO commit_meta (hash_id, author, message, timestamp, repo_id) VALUES ('c1', 'Ada', 'one', ?, ?)")
                .bind(now)
                .bind(repo_id)
                .execute(&db)
                .await
                .unwrap();
        }

        MIGRATOR.undo(&db, COMMIT_PER_REPO - 1).await.unwrap();

        // The row stored first wins.
        let rows: Vec<(String, i64)> = sqlx::query_as("SELECT hash_id, repo_id FROM commit_meta")
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(rows, vec![("c1".to_string(), 1)]);
    }

    #[tokio::test]
    async fn migrations_revert_cleanly() {
        let db = test_db().await;
        MIGRATOR.undo(&db, 0).await.unwrap();
        let (tables,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_sqlx%' ESCAPE '\\' AND name != 'sqlite_sequence'",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(tables, 0);
    }
}

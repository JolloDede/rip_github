//! Looking up repositories for the code browser pages.

use rip_api::Visibility;
use sqlx::FromRow;

use super::{Db, models::Repo};

/// A repository row with its owner's username.
#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct OwnedRepo {
    #[sqlx(flatten)]
    pub repo: Repo,
    pub owner_username: String,
}

/// The repository `name` of user `owner`, both compared without case like the
/// unique indexes do. Repositories without an owner are never found here.
pub async fn repo_by_owner_and_name(
    db: &Db,
    owner: &str,
    name: &str,
) -> sqlx::Result<Option<OwnedRepo>> {
    sqlx::query_as(
        r#"SELECT repo.*, "user".username AS owner_username
           FROM repo JOIN "user" ON "user".id = repo.owner_id
           WHERE "user".username = ? COLLATE NOCASE AND repo.name = ? COLLATE NOCASE"#,
    )
    .bind(owner)
    .bind(name)
    .fetch_optional(db)
    .await
}

pub async fn set_visibility(db: &Db, repo_id: i64, visibility: Visibility) -> sqlx::Result<()> {
    sqlx::query("UPDATE repo SET visibility = ? WHERE id = ?")
        .bind(visibility)
        .bind(repo_id)
        .execute(db)
        .await?;
    Ok(())
}

/// Every repository that has an owner, private ones included, by owner and
/// name. Pass each through `access::decide` before showing it.
pub async fn all(db: &Db) -> sqlx::Result<Vec<OwnedRepo>> {
    sqlx::query_as(
        r#"SELECT repo.*, "user".username AS owner_username
           FROM repo JOIN "user" ON "user".id = repo.owner_id
           ORDER BY "user".username COLLATE NOCASE, repo.name COLLATE NOCASE"#,
    )
    .fetch_all(db)
    .await
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;
    use crate::db::models::User;
    use crate::test_util::{test_db, test_user};

    async fn insert(db: &Db, owner: &User, name: &str, visibility: Visibility) -> Repo {
        sqlx::query_as(
            "INSERT INTO repo (owner_id, name, description, visibility, path, created_at)
             VALUES (?, ?, '', ?, ?, ?) RETURNING *",
        )
        .bind(owner.id)
        .bind(name)
        .bind(visibility)
        .bind(format!("/r/{}/{name}.git", owner.username))
        .bind(Utc::now())
        .fetch_one(db)
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn finds_by_owner_and_name_ignoring_case() {
        let db = test_db().await;
        let ada = test_user(&db, "ada").await;
        let repo = insert(&db, &ada, "Site", Visibility::Public).await;

        let found = repo_by_owner_and_name(&db, "ADA", "site")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.repo, repo);
        assert_eq!(found.owner_username, "ada");
        assert!(
            repo_by_owner_and_name(&db, "ada", "other")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            repo_by_owner_and_name(&db, "bob", "Site")
                .await
                .unwrap()
                .is_none()
        );
    }
}

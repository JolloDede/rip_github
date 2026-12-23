//! `POST {API_PREFIX}{COMMITS_ROUTE}`: the post-receive hook reports a pushed commit.
//!
//! The hook runs on the server machine without a user session, so the route is
//! guarded by the shared secret `rip_api::HOOK_SECRET_ENV` instead.

use axum::{
    Json,
    extract::{State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use rip_api::{ApiErrorBody, NewCommit};
use sha2::{Digest, Sha256};

use super::api_error;
use crate::{AppState, db::Db};

/// `201` with the stored commit when it is new, `200` when the commit was
/// already stored (the hook resends a branch's whole history when the branch
/// is new), else an [`ApiErrorBody`]; see `rip_api::COMMITS_ROUTE` for the codes.
pub async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<NewCommit>, JsonRejection>,
) -> Response {
    // The secret is checked before the body is looked at.
    let Some(secret) = state.hook_secret.as_deref() else {
        tracing::warn!(
            "a commit was posted, but {} is not set, so it was refused",
            rip_api::HOOK_SECRET_ENV
        );
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "hook_secret_unset",
            "The server has no hook secret configured, so it accepts no commits.",
        );
    };
    if !bearer_matches(&headers, secret) {
        return error(
            StatusCode::UNAUTHORIZED,
            "bad_hook_secret",
            "Missing or wrong hook secret.",
        );
    }

    let commit = match body {
        Ok(Json(commit)) => commit,
        Err(rejection) => {
            return api_error(
                rejection.status(),
                ApiErrorBody {
                    code: "invalid_body".into(),
                    message: rejection.body_text(),
                    field: None,
                },
            );
        }
    };
    if !is_commit_hash(&commit.hash_id) {
        return api_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            ApiErrorBody {
                code: "invalid_hash".into(),
                message: "hash_id must be a full lowercase hex commit hash.".into(),
                field: Some("hash_id".into()),
            },
        );
    }

    match store_commit(&state.db, &commit).await {
        Ok(Stored::Created) => (StatusCode::CREATED, Json(commit)).into_response(),
        Ok(Stored::AlreadyThere) => (StatusCode::OK, Json(commit)).into_response(),
        Ok(Stored::UnknownRepo) => api_error(
            StatusCode::NOT_FOUND,
            ApiErrorBody {
                code: "repo_not_found".into(),
                message: "No repository is stored at that path.".into(),
                field: Some("repo_path".into()),
            },
        ),
        Err(err) => {
            tracing::error!("storing commit {}: {err:#}", commit.hash_id);
            api_error(StatusCode::INTERNAL_SERVER_ERROR, ApiErrorBody::internal())
        }
    }
}

fn error(status: StatusCode, code: &str, message: &str) -> Response {
    api_error(
        status,
        ApiErrorBody {
            code: code.into(),
            message: message.into(),
            field: None,
        },
    )
}

/// Whether the request carries `Authorization: Bearer <secret>`. Compares
/// SHA-256 digests, so the time taken does not tell how much of a guess was right.
fn bearer_matches(headers: &HeaderMap, secret: &str) -> bool {
    let Some(given) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
    else {
        return false;
    };
    Sha256::digest(given.trim().as_bytes()) == Sha256::digest(secret.as_bytes())
}

/// A full SHA-1 or SHA-256 object name, as `git show --format=%H` prints it.
fn is_commit_hash(hash: &str) -> bool {
    matches!(hash.len(), 40 | 64) && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

enum Stored {
    Created,
    AlreadyThere,
    UnknownRepo,
}

/// Inserts the commit into `commit_meta` for the repository found by its path,
/// linked to an `author` row (found by e-mail, or created and tied to the user
/// with that e-mail). Every repository that has the commit gets its own row.
async fn store_commit(db: &Db, commit: &NewCommit) -> anyhow::Result<Stored> {
    let Some(repo_id) = repo_id_by_path(db, &commit.repo_path).await? else {
        return Ok(Stored::UnknownRepo);
    };

    // Takes the write lock up front. A plain `BEGIN` takes it at the first
    // INSERT, and SQLite refuses that at once ("database is locked") when
    // another connection started writing after our SELECT.
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM commit_meta WHERE repo_id = ? AND hash_id = ?)",
    )
    .bind(repo_id)
    .bind(&commit.hash_id)
    .fetch_one(&mut *tx)
    .await?;
    if exists {
        return Ok(Stored::AlreadyThere);
    }

    let author_id: Option<(i64,)> =
        sqlx::query_as("SELECT id FROM author WHERE e_mail = ? COLLATE NOCASE ORDER BY id LIMIT 1")
            .bind(&commit.author_email)
            .fetch_optional(&mut *tx)
            .await?;
    let author_id = match author_id {
        Some((id,)) => id,
        None => {
            let (id,): (i64,) = sqlx::query_as(
                r#"INSERT INTO author (user_id, e_mail, name)
                   VALUES ((SELECT id FROM "user" WHERE e_mail = ? COLLATE NOCASE), ?, ?)
                   RETURNING id"#,
            )
            .bind(&commit.author_email)
            .bind(&commit.author_email)
            .bind(&commit.author_name)
            .fetch_one(&mut *tx)
            .await?;
            id
        }
    };

    let inserted = sqlx::query(
        "INSERT INTO commit_meta (hash_id, author, message, timestamp, refs, repo_id, author_id)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (repo_id, hash_id) DO NOTHING",
    )
    .bind(&commit.hash_id)
    .bind(&commit.author_name)
    .bind(&commit.message)
    .bind(commit.timestamp)
    .bind(&commit.ref_name)
    .bind(repo_id)
    .bind(author_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;

    Ok(if inserted == 1 {
        Stored::Created
    } else {
        Stored::AlreadyThere
    })
}

/// The repository stored at `path`. The hook sends a canonical path, while
/// `repo.path` is only made absolute, so a path through a symlink is matched
/// by canonicalizing the stored paths when the exact match misses.
async fn repo_id_by_path(db: &Db, path: &str) -> sqlx::Result<Option<i64>> {
    let exact: Option<(i64,)> = sqlx::query_as("SELECT id FROM repo WHERE path = ?")
        .bind(path)
        .fetch_optional(db)
        .await?;
    if let Some((id,)) = exact {
        return Ok(Some(id));
    }

    let wanted = std::path::Path::new(path);
    let repos: Vec<(i64, String)> = sqlx::query_as("SELECT id, path FROM repo")
        .fetch_all(db)
        .await?;
    Ok(repos.into_iter().find_map(|(id, stored)| {
        std::fs::canonicalize(&stored)
            .is_ok_and(|canonical| canonical == wanted)
            .then_some(id)
    }))
}

#[cfg(test)]
mod tests {
    use axum::{
        Router,
        body::{Body, to_bytes},
        http::Request,
    };
    use chrono::DateTime;
    use rip_api::{API_PREFIX, COMMITS_ROUTE, CreateRepoRequest};
    use serde_json::Value;
    use tower::ServiceExt;

    use crate::{
        api::api_handler,
        db::models::{Author, CommitMeta},
        repos::create_repo,
        test_util::{TempDir, test_db, test_user},
    };

    use super::*;

    const SECRET: &str = "test-hook-secret";
    const HASH: &str = "0545934ee7c995916b90433cf1018178f1035249";

    struct Setup {
        app: Router,
        db: Db,
        repo_path: String,
        root: TempDir,
    }

    async fn setup(secret: Option<&str>) -> Setup {
        let db = test_db().await;
        let root = TempDir::new();
        let user = test_user(&db, "ada").await;
        let repo = create_repo(
            &db,
            root.path(),
            &user,
            CreateRepoRequest {
                name: "rip_git".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let app = Router::new()
            .nest(API_PREFIX, api_handler())
            .with_state(AppState {
                db: db.clone(),
                repos_root: root.path().to_path_buf(),
                hook_secret: secret.map(str::to_string),
            });
        Setup {
            app,
            db,
            repo_path: repo.path,
            root,
        }
    }

    fn commit(repo_path: &str) -> NewCommit {
        NewCommit {
            repo_path: repo_path.into(),
            hash_id: HASH.into(),
            author_name: "Ada".into(),
            author_email: "ADA@example.com".into(),
            message: "First commit".into(),
            timestamp: DateTime::parse_from_rfc3339("2026-12-15T20:15:21+01:00")
                .unwrap()
                .to_utc(),
            ref_name: "refs/heads/main".into(),
        }
    }

    async fn post(app: &Router, secret: Option<&str>, body: &str) -> (StatusCode, Value) {
        let mut request = Request::post(format!("{API_PREFIX}{COMMITS_ROUTE}"))
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(secret) = secret {
            request = request.header(header::AUTHORIZATION, format!("Bearer {secret}"));
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    async fn commits(db: &Db) -> Vec<CommitMeta> {
        sqlx::query_as("SELECT * FROM commit_meta")
            .fetch_all(db)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn stores_a_new_commit_once() {
        let s = setup(Some(SECRET)).await;
        let body = serde_json::to_string(&commit(&s.repo_path)).unwrap();

        let (status, json) = post(&s.app, Some(SECRET), &body).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(json["hash_id"], HASH);

        let stored = commits(&s.db).await;
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].hash_id, HASH);
        assert_eq!(stored[0].author, "Ada");
        assert_eq!(stored[0].message, "First commit");
        assert_eq!(stored[0].refs.as_deref(), Some("refs/heads/main"));
        assert_eq!(stored[0].timestamp, commit("").timestamp);

        // The author is tied to the user with that e-mail, ignoring case.
        let author: Author = sqlx::query_as("SELECT * FROM author WHERE id = ?")
            .bind(stored[0].author_id)
            .fetch_one(&s.db)
            .await
            .unwrap();
        assert_eq!(author.e_mail, "ADA@example.com");
        assert!(author.user_id.is_some());

        // Sending it again changes nothing.
        let (status, _) = post(&s.app, Some(SECRET), &body).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(commits(&s.db).await.len(), 1);
        let (authors,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM author")
            .fetch_one(&s.db)
            .await
            .unwrap();
        assert_eq!(authors, 1);
    }

    #[tokio::test]
    async fn refuses_a_missing_or_wrong_secret() {
        let s = setup(Some(SECRET)).await;
        let body = serde_json::to_string(&commit(&s.repo_path)).unwrap();

        for secret in [None, Some("wrong"), Some("")] {
            let (status, json) = post(&s.app, secret, &body).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{secret:?}");
            assert_eq!(json["code"], "bad_hook_secret");
        }
        // The secret is checked before the body.
        let (status, _) = post(&s.app, None, "not json").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        assert!(commits(&s.db).await.is_empty());
    }

    #[tokio::test]
    async fn refuses_everything_without_a_configured_secret() {
        let s = setup(None).await;
        let body = serde_json::to_string(&commit(&s.repo_path)).unwrap();

        let (status, json) = post(&s.app, Some(SECRET), &body).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(json["code"], "hook_secret_unset");
        assert!(commits(&s.db).await.is_empty());
    }

    #[tokio::test]
    async fn unknown_repository_answers_404() {
        let s = setup(Some(SECRET)).await;
        let body = serde_json::to_string(&commit("/nowhere/x.git")).unwrap();

        let (status, json) = post(&s.app, Some(SECRET), &body).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json["code"], "repo_not_found");
        assert!(commits(&s.db).await.is_empty());
    }

    #[tokio::test]
    async fn bad_bodies_answer_422_or_400() {
        let s = setup(Some(SECRET)).await;

        let mut bad_hash = commit(&s.repo_path);
        bad_hash.hash_id = "HEAD".into();
        let (status, json) = post(
            &s.app,
            Some(SECRET),
            &serde_json::to_string(&bad_hash).unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(json["code"], "invalid_hash");

        let (status, json) = post(&s.app, Some(SECRET), "not json").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json["code"], "invalid_body");

        let (status, json) = post(&s.app, Some(SECRET), r#"{"hash_id":"x"}"#).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(json["code"], "invalid_body");

        assert!(commits(&s.db).await.is_empty());
    }

    #[tokio::test]
    async fn the_same_commit_is_stored_for_each_repository() {
        let s = setup(Some(SECRET)).await;
        let owner = crate::db::auth::user_by_username(&s.db, "ada")
            .await
            .unwrap()
            .unwrap();
        let fork = create_repo(
            &s.db,
            s.root.path(),
            &owner,
            CreateRepoRequest {
                name: "rip_git-fork".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        for path in [&s.repo_path, &fork.path] {
            let body = serde_json::to_string(&commit(path)).unwrap();
            let (status, _) = post(&s.app, Some(SECRET), &body).await;
            assert_eq!(status, StatusCode::CREATED, "{path}");
            // Each repository still gets it only once.
            let (status, _) = post(&s.app, Some(SECRET), &body).await;
            assert_eq!(status, StatusCode::OK, "{path}");
        }

        let mut repos: Vec<i64> = commits(&s.db).await.iter().map(|c| c.repo_id).collect();
        repos.sort();
        assert_eq!(repos, vec![1, fork.id]);
    }

    /// Needs a database file: the shared in-memory one has a single connection.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn commits_posted_at_the_same_time_are_all_stored() {
        let root = TempDir::new();
        let url = format!("sqlite://{}/db.sqlite", root.path().display());
        let db = crate::db::connect(&url).await.unwrap();
        let user = test_user(&db, "ada").await;
        let req = CreateRepoRequest { name: "rip_git".into(), ..Default::default() };
        let repo = create_repo(&db, root.path(), &user, req).await.unwrap();

        let tasks: Vec<_> = (0..100)
            .map(|i| {
                let (db, mut commit) = (db.clone(), commit(&repo.path));
                commit.hash_id = format!("{i:040x}");
                tokio::spawn(async move { store_commit(&db, &commit).await.map(|_| ()) })
            })
            .collect();
        for task in tasks {
            task.await.unwrap().unwrap();
        }
        assert_eq!(commits(&db).await.len(), 100);
    }

    #[test]
    fn commit_hashes() {
        assert!(is_commit_hash(HASH));
        assert!(is_commit_hash(&"a".repeat(64)));
        assert!(!is_commit_hash(&HASH.to_uppercase()));
        assert!(!is_commit_hash(&HASH[..39]));
        assert!(!is_commit_hash("main"));
    }
}

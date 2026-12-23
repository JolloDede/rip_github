//! Queries for users, password logins and sessions.
//!
//! OAuth logins will go through `oauth_account` (see the initial migration): look
//! the row up by `(provider, provider_account_id)`, and on a first login create
//! a `user` with `password_hash = NULL` plus the `oauth_account` row.

use chrono::{DateTime, Utc};

use super::Db;
use super::models::{Session, User};

/// Why a new user could not be created.
#[derive(Debug)]
pub enum CreateUserError {
    UsernameTaken,
    EmailTaken,
    Db(sqlx::Error),
}

impl From<sqlx::Error> for CreateUserError {
    fn from(err: sqlx::Error) -> Self {
        // Two registrations racing for the same name pass the existence check
        // below, and the unique index catches the second one.
        if let Some(db_err) = err.as_database_error() {
            if db_err.is_unique_violation() {
                return if db_err.message().contains("e_mail") {
                    CreateUserError::EmailTaken
                } else {
                    CreateUserError::UsernameTaken
                };
            }
        }
        CreateUserError::Db(err)
    }
}

/// Creates a user who signs in with a password. The first user on a fresh
/// install becomes `admin`, everyone after that `user`.
pub async fn create_password_user(
    db: &Db,
    username: &str,
    e_mail: &str,
    password_hash: &str,
    now: DateTime<Utc>,
) -> Result<User, CreateUserError> {
    if user_by_username(db, username).await?.is_some() {
        return Err(CreateUserError::UsernameTaken);
    }
    if user_by_e_mail(db, e_mail).await?.is_some() {
        return Err(CreateUserError::EmailTaken);
    }

    let user = sqlx::query_as(
        r#"INSERT INTO "user" (username, e_mail, created_at, role, password_hash)
           VALUES (?, ?, ?, CASE WHEN EXISTS (SELECT 1 FROM "user") THEN 'user' ELSE 'admin' END, ?)
           RETURNING *"#,
    )
    .bind(username)
    .bind(e_mail)
    .bind(now)
    .bind(password_hash)
    .fetch_one(db)
    .await?;

    Ok(user)
}

pub async fn user_by_username(db: &Db, username: &str) -> sqlx::Result<Option<User>> {
    sqlx::query_as(r#"SELECT * FROM "user" WHERE username = ? COLLATE NOCASE"#)
        .bind(username)
        .fetch_optional(db)
        .await
}

pub async fn user_by_e_mail(db: &Db, e_mail: &str) -> sqlx::Result<Option<User>> {
    sqlx::query_as(r#"SELECT * FROM "user" WHERE e_mail = ? COLLATE NOCASE"#)
        .bind(e_mail)
        .fetch_optional(db)
        .await
}

/// Finds the user for a login form, which takes a username or an e-mail address.
pub async fn user_by_login(db: &Db, login: &str) -> sqlx::Result<Option<User>> {
    if login.contains('@') {
        user_by_e_mail(db, login).await
    } else {
        user_by_username(db, login).await
    }
}

pub async fn record_login(db: &Db, user_id: i64, now: DateTime<Utc>) -> sqlx::Result<()> {
    sqlx::query(r#"UPDATE "user" SET last_login = ? WHERE id = ?"#)
        .bind(now)
        .bind(user_id)
        .execute(db)
        .await?;
    Ok(())
}

/// Stores a new session, and deletes every expired one on the way.
pub async fn create_session(
    db: &Db,
    token_hash: &str,
    user_id: i64,
    now: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> sqlx::Result<()> {
    // Browsers drop the cookie when it expires, so nobody asks for these again.
    sqlx::query("DELETE FROM session WHERE expires_at <= ?")
        .bind(now)
        .execute(db)
        .await?;
    sqlx::query("INSERT INTO session (token_hash, user_id, created_at, expires_at) VALUES (?, ?, ?, ?)")
        .bind(token_hash)
        .bind(user_id)
        .bind(now)
        .bind(expires_at)
        .execute(db)
        .await?;
    Ok(())
}

/// The user a session belongs to, or `None` when the session does not exist or
/// has expired. An expired session is deleted on the way.
pub async fn user_for_session(
    db: &Db,
    token_hash: &str,
    now: DateTime<Utc>,
) -> sqlx::Result<Option<User>> {
    let Some(session): Option<Session> =
        sqlx::query_as("SELECT * FROM session WHERE token_hash = ?")
            .bind(token_hash)
            .fetch_optional(db)
            .await?
    else {
        return Ok(None);
    };

    if session.expires_at <= now {
        delete_session(db, token_hash).await?;
        return Ok(None);
    }

    sqlx::query_as(r#"SELECT * FROM "user" WHERE id = ?"#)
        .bind(session.user_id)
        .fetch_optional(db)
        .await
}

pub async fn delete_session(db: &Db, token_hash: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM session WHERE token_hash = ?")
        .bind(token_hash)
        .execute(db)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use chrono::Duration;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    use super::*;
    use crate::db::MIGRATOR;

    async fn test_db() -> Db {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .unwrap()
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        MIGRATOR.run(&pool).await.unwrap();
        pool
    }

    #[tokio::test]
    async fn first_user_is_admin_and_names_are_unique_ignoring_case() {
        let db = test_db().await;
        let now = Utc::now();

        let first = create_password_user(&db, "Dennis", "d@example.com", "hash", now)
            .await
            .unwrap();
        assert_eq!(first.role, "admin");
        assert_eq!(first.password_hash.as_deref(), Some("hash"));

        let second = create_password_user(&db, "ada", "ada@example.com", "hash", now)
            .await
            .unwrap();
        assert_eq!(second.role, "user");

        assert!(matches!(
            create_password_user(&db, "dennis", "other@example.com", "hash", now).await,
            Err(CreateUserError::UsernameTaken)
        ));
        assert!(matches!(
            create_password_user(&db, "other", "D@Example.com", "hash", now).await,
            Err(CreateUserError::EmailTaken)
        ));

        assert_eq!(user_by_login(&db, "DENNIS").await.unwrap().unwrap().id, first.id);
        assert_eq!(user_by_login(&db, "ADA@example.com").await.unwrap().unwrap().id, second.id);
        assert!(user_by_login(&db, "nobody").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn sessions_expire_and_can_be_deleted() {
        let db = test_db().await;
        let now = Utc::now();
        let user = create_password_user(&db, "dennis", "d@example.com", "hash", now)
            .await
            .unwrap();

        create_session(&db, "live", user.id, now, now + Duration::days(1)).await.unwrap();
        create_session(&db, "old", user.id, now, now - Duration::seconds(1)).await.unwrap();
        create_session(&db, "older", user.id, now, now - Duration::days(1)).await.unwrap();
        // Each new session cleared out the ones expired before it.
        let left: Vec<(String,)> = sqlx::query_as("SELECT token_hash FROM session ORDER BY token_hash")
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(left, [("live".to_string(),), ("older".to_string(),)]);
        create_session(&db, "old", user.id, now, now - Duration::seconds(1)).await.unwrap();

        assert_eq!(user_for_session(&db, "live", now).await.unwrap().unwrap().id, user.id);
        assert!(user_for_session(&db, "old", now).await.unwrap().is_none());
        assert!(user_for_session(&db, "missing", now).await.unwrap().is_none());

        delete_session(&db, "live").await.unwrap();
        assert!(user_for_session(&db, "live", now).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn oauth_only_users_have_no_password() {
        let db = test_db().await;
        let now = Utc::now();
        let user: User = sqlx::query_as(
            r#"INSERT INTO "user" (username, e_mail, created_at, role) VALUES ('gh', 'gh@example.com', ?, 'user') RETURNING *"#,
        )
        .bind(now)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(user.password_hash, None);

        let insert = r#"INSERT INTO oauth_account
            (user_id, provider, provider_account_id, created_at, updated_at)
            VALUES (?, 'github', '12345', ?, ?)"#;
        sqlx::query(insert).bind(user.id).bind(now).bind(now).execute(&db).await.unwrap();
        // The same provider account cannot be linked twice.
        assert!(sqlx::query(insert).bind(user.id).bind(now).bind(now).execute(&db).await.is_err());
    }
}

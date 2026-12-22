//! Helpers shared by the server's tests: an in-memory database, users and
//! sessions, and a temporary directory.

use std::{
    path::{Path, PathBuf},
    str::FromStr,
    sync::atomic::{AtomicU32, Ordering},
};

use chrono::{Duration, Utc};
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use crate::db::{self, Db, MIGRATOR, models::User};

/// A migrated in-memory database. A single connection, since every `:memory:`
/// connection is its own database.
pub async fn test_db() -> Db {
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

/// A password user called `username`.
pub async fn test_user(db: &Db, username: &str) -> User {
    db::auth::create_password_user(
        db,
        username,
        &format!("{username}@example.com"),
        "not-a-real-hash",
        Utc::now(),
    )
    .await
    .unwrap()
}

/// Starts a session for `user` and returns the `Cookie` header value that sends it.
pub async fn session_cookie(db: &Db, user: &User) -> String {
    let token = format!("test-token-{}", user.id);
    let now = Utc::now();
    db::auth::create_session(
        db,
        &hex::encode(Sha256::digest(token.as_bytes())),
        user.id,
        now,
        now + Duration::days(1),
    )
    .await
    .unwrap();
    // `handlers::auth::SESSION_COOKIE`, which is private to that module.
    format!("rip_session={token}")
}

/// A fresh directory under the system temp dir, removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "rip_git-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Gives `user` the password `password`. The hash uses the smallest Argon2
/// parameters, which the hash itself records, so checking it stays fast in
/// debug builds.
pub async fn set_password(db: &Db, user: &User, password: &str) {
    use argon2::{Algorithm, Argon2, Params, PasswordHasher, Version, password_hash::SaltString};

    let params = Params::new(Params::MIN_M_COST, Params::MIN_T_COST, Params::MIN_P_COST, None).unwrap();
    let salt = SaltString::generate(&mut rand::rngs::OsRng);
    let hash = Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password(password.as_bytes(), &salt)
        .unwrap()
        .to_string();
    sqlx::query(r#"UPDATE "user" SET password_hash = ? WHERE id = ?"#)
        .bind(hash)
        .bind(user.id)
        .execute(db)
        .await
        .unwrap();
}

/// Creates an access token for `user` and returns it.
pub async fn access_token(db: &Db, user: &User) -> String {
    let token = crate::handlers::generate_token();
    db::tokens::create_token(db, user.id, "test", &crate::handlers::hash_token(&token), Utc::now())
        .await
        .unwrap();
    token
}

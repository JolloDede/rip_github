//! Argon2 password hashes, and checking a login (username or e-mail) with a
//! password. The login form (`handlers::auth`) and HTTP Basic auth for git
//! (`git_http`) both go through [`check_login`], so they treat unknown users,
//! users without a password and wrong passwords the same way.

use std::sync::LazyLock;

use anyhow::anyhow;
use argon2::{
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString,
};
use rand::rngs::OsRng;

use crate::db::{self, Db, models::User};

/// Argon2 is slow on purpose, so it runs on the blocking thread pool.
pub async fn hash(password: String) -> anyhow::Result<String> {
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|err| anyhow!("hashing a password: {err}"))
    })
    .await?
}

/// Whether `password` matches the PHC string `hash`. A malformed hash never matches.
pub async fn verify(password: String, hash: String) -> anyhow::Result<bool> {
    Ok(tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash)
            .and_then(|hash| Argon2::default().verify_password(password.as_bytes(), &hash))
            .is_ok()
    })
    .await?)
}

/// Checked against when a login names no user, so that case takes as long as a wrong password.
static DUMMY_HASH: LazyLock<String> = LazyLock::new(|| {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(b"not a real password", &salt)
        .expect("hashing a constant cannot fail")
        .to_string()
});

/// The user `login` (a username or an e-mail address) if `password` is theirs.
///
/// Users without a password (OAuth-only) and unknown users take the same
/// path, and still pay for one hash check, so the answer does not tell an
/// attacker which usernames exist.
pub async fn check_login(db: &Db, login: &str, password: &str) -> anyhow::Result<Option<User>> {
    let user = db::auth::user_by_login(db, login).await?;
    let stored_hash = user
        .as_ref()
        .and_then(|user| user.password_hash.clone())
        .unwrap_or_else(|| DUMMY_HASH.clone());
    let password_ok = verify(password.to_string(), stored_hash).await?;
    Ok(user.filter(|user| password_ok && user.password_hash.is_some()))
}

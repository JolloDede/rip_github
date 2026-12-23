//! Argon2 password hashes, and checking a login (username or e-mail) with a
//! password. The login form (`handlers::auth`) and HTTP Basic auth for git
//! (`git_http`) both go through [`check_login`], so they treat unknown users,
//! users without a password and wrong passwords the same way.

use std::sync::{Arc, LazyLock};

use anyhow::anyhow;
use argon2::{
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString,
};
use rand::rngs::OsRng;
use tokio::sync::Semaphore;

use crate::db::{self, Db, models::User};

/// How many Argon2 runs may happen at once. Each one takes about 19 MB, and
/// anyone can start one with a wrong password, so without a limit a burst of
/// logins could use up the server's memory. The rest wait their turn.
const MAX_CONCURRENT: usize = 4;

static SLOTS: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_CONCURRENT)));

/// Runs `work` on the blocking thread pool once one of `slots` is free. The
/// slot is held until `work` is done, even if the caller has gone away.
async fn run_limited<T: Send + 'static>(
    slots: &Arc<Semaphore>,
    work: impl FnOnce() -> T + Send + 'static,
) -> anyhow::Result<T> {
    let slot = slots.clone().acquire_owned().await?;
    Ok(tokio::task::spawn_blocking(move || {
        let _slot = slot;
        work()
    })
    .await?)
}

/// Argon2 is slow on purpose, so it runs on the blocking thread pool.
pub async fn hash(password: String) -> anyhow::Result<String> {
    run_limited(&SLOTS, move || {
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
    run_limited(&SLOTS, move || {
        PasswordHash::new(&hash)
            .and_then(|hash| Argon2::default().verify_password(password.as_bytes(), &hash))
            .is_ok()
    })
    .await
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

#[cfg(test)]
mod tests {
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    use super::*;

    #[tokio::test]
    async fn only_so_many_run_at_once() {
        let slots = Arc::new(Semaphore::new(2));
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let tasks: Vec<_> = (0..10)
            .map(|_| {
                let (slots, running, most) = (slots.clone(), running.clone(), most.clone());
                tokio::spawn(async move {
                    run_limited(&slots, move || {
                        most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(10));
                        running.fetch_sub(1, Ordering::SeqCst);
                    })
                    .await
                    .unwrap();
                })
            })
            .collect();
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(most.load(Ordering::SeqCst), 2);
    }
}

//! Users' SSH public keys, which the git SSH server (`crate::ssh`) signs
//! people in with.
//!
//! A key is stored as its OpenSSH line without the comment, and found by its
//! SHA-256 fingerprint. The fingerprint is unique, so a key belongs to at most
//! one user and always names who is pushing.

use std::fmt;

use chrono::{DateTime, Utc};
use russh::keys::{Algorithm, HashAlg, PublicKey};

use super::{
    Db,
    models::{SshKey, User},
};

/// Longest key name accepted, in characters.
pub const NAME_MAX: usize = 100;

/// Longest public key line accepted, in bytes. A 16384-bit RSA key is about
/// 2.8 KB, so this leaves room without accepting megabytes.
pub const LINE_MAX: usize = 8 * 1024;

/// Why [`parse_public_key`] or [`add_key`] refused a key. `Display` is a
/// message to show the user.
#[derive(Debug)]
pub enum AddKeyError {
    /// Not an OpenSSH public key line.
    Invalid,
    /// A key type the SSH server cannot check signatures for.
    UnsupportedType(String),
    NameTooLong,
    /// The key is already registered, to this user or someone else.
    Taken,
    Db(sqlx::Error),
}

impl fmt::Display for AddKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AddKeyError::Invalid => f.write_str(
                "That is not an SSH public key. Paste one line like \
                 \"ssh-ed25519 AAAA... you@example.com\", for example from ~/.ssh/id_ed25519.pub.",
            ),
            AddKeyError::UnsupportedType(algorithm) => {
                write!(f, "Keys of type {algorithm} are not supported. Use an ed25519, ECDSA or RSA key.")
            }
            AddKeyError::NameTooLong => write!(f, "Key names can be at most {NAME_MAX} characters long."),
            AddKeyError::Taken => f.write_str("That key is already in use."),
            AddKeyError::Db(err) => write!(f, "database error: {err}"),
        }
    }
}

impl From<sqlx::Error> for AddKeyError {
    fn from(err: sqlx::Error) -> Self {
        // Two requests racing to add the same key both pass the lookup, and
        // the unique constraint catches the second.
        match err.as_database_error() {
            Some(db_err) if db_err.is_unique_violation() => AddKeyError::Taken,
            _ => AddKeyError::Db(err),
        }
    }
}

/// A public key line that passed [`parse_public_key`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedKey {
    /// The OpenSSH line without the comment.
    pub public_key: String,
    /// `SHA256:<base64>`.
    pub fingerprint: String,
    /// The comment after the key, empty when there was none.
    pub comment: String,
}

/// The `SHA256:...` fingerprint of `key`, the form stored in `ssh_key.fingerprint`.
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// Parses one OpenSSH public key line (`<type> <base64> [comment]`), as found
/// in `~/.ssh/id_*.pub`. Surrounding whitespace is ignored; several lines,
/// `authorized_keys` options, certificates and private keys are refused.
pub fn parse_public_key(line: &str) -> Result<ParsedKey, AddKeyError> {
    let line = line.trim();
    if line.is_empty() || line.len() > LINE_MAX || line.contains(['\n', '\r']) {
        return Err(AddKeyError::Invalid);
    }
    let mut key = PublicKey::from_openssh(line).map_err(|_| AddKeyError::Invalid)?;
    match key.algorithm() {
        Algorithm::Ed25519
        | Algorithm::Ecdsa { .. }
        | Algorithm::Rsa { .. }
        | Algorithm::SkEd25519
        | Algorithm::SkEcdsaSha2NistP256 => {}
        other => return Err(AddKeyError::UnsupportedType(other.to_string())),
    }
    let comment = key.comment().to_string();
    key.set_comment("");
    let public_key = key.to_openssh().map_err(|_| AddKeyError::Invalid)?;
    Ok(ParsedKey {
        public_key: public_key.trim().to_string(),
        fingerprint: fingerprint(&key),
        comment,
    })
}

/// Registers the key in `line` for `user_id`. `name` defaults to the key's
/// comment, or to its type when it has none.
pub async fn add_key(
    db: &Db,
    user_id: i64,
    name: &str,
    line: &str,
    now: DateTime<Utc>,
) -> Result<SshKey, AddKeyError> {
    let parsed = parse_public_key(line)?;
    let name = match name.trim() {
        "" if !parsed.comment.trim().is_empty() => parsed.comment.trim().to_string(),
        "" => parsed
            .public_key
            .split_once(' ')
            .map_or("key", |(algorithm, _)| algorithm)
            .to_string(),
        name => name.to_string(),
    };
    if name.chars().count() > NAME_MAX {
        return Err(AddKeyError::NameTooLong);
    }

    let key = sqlx::query_as(
        "INSERT INTO ssh_key (user_id, name, public_key, fingerprint, created_at)
         VALUES (?, ?, ?, ?, ?) RETURNING *",
    )
    .bind(user_id)
    .bind(&name)
    .bind(&parsed.public_key)
    .bind(&parsed.fingerprint)
    .bind(now)
    .fetch_one(db)
    .await?;
    Ok(key)
}

/// The keys of `user_id`, oldest first.
pub async fn keys_of_user(db: &Db, user_id: i64) -> sqlx::Result<Vec<SshKey>> {
    sqlx::query_as("SELECT * FROM ssh_key WHERE user_id = ? ORDER BY created_at, id")
        .bind(user_id)
        .fetch_all(db)
        .await
}

/// Deletes key `id` if it belongs to `user_id`. Returns whether a key was deleted.
pub async fn delete_key(db: &Db, user_id: i64, id: i64) -> sqlx::Result<bool> {
    let result = sqlx::query("DELETE FROM ssh_key WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(user_id)
        .execute(db)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// The user the key with `fingerprint` belongs to, if it is registered.
pub async fn user_for_fingerprint(db: &Db, fingerprint: &str) -> sqlx::Result<Option<User>> {
    sqlx::query_as(
        r#"SELECT "user".* FROM ssh_key JOIN "user" ON "user".id = ssh_key.user_id
           WHERE ssh_key.fingerprint = ?"#,
    )
    .bind(fingerprint)
    .fetch_optional(db)
    .await
}

/// Notes that the key with `fingerprint` was just used to sign in.
pub async fn record_use(db: &Db, fingerprint: &str, now: DateTime<Utc>) -> sqlx::Result<()> {
    sqlx::query("UPDATE ssh_key SET last_used_at = ? WHERE fingerprint = ?")
        .bind(now)
        .bind(fingerprint)
        .execute(db)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{test_db, test_user};

    /// A real ed25519 key from `ssh-keygen -t ed25519 -C ada@laptop`.
    const ADA_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIKnMDC5DZxn0yitSCYVm0RSkfPHcLnpVoanNRJiNrJ7D ada@laptop";
    const ADA_FINGERPRINT: &str = "SHA256:tj6Mndb2KVc7QDtxf1F9j4U8B2kRWX1B6wrAIH5toZ4";

    #[test]
    fn parses_a_key_line_and_drops_the_comment() {
        let parsed = parse_public_key(&format!("  {ADA_KEY}\n")).unwrap();
        assert_eq!(
            parsed.public_key,
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIKnMDC5DZxn0yitSCYVm0RSkfPHcLnpVoanNRJiNrJ7D"
        );
        assert_eq!(parsed.comment, "ada@laptop");
        // What `ssh-keygen -l` prints for it.
        assert_eq!(parsed.fingerprint, ADA_FINGERPRINT);
        // The comment is not part of the key.
        let bare = parse_public_key(&parsed.public_key).unwrap();
        assert_eq!(bare.fingerprint, parsed.fingerprint);
        assert_eq!(bare.comment, "");
    }

    #[test]
    fn refuses_garbage() {
        for line in [
            "",
            "hello",
            "ssh-ed25519",
            "ssh-ed25519 not-base64!",
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIKnMDC5DZxn0yitSCYVm0RSkfPHcLnpVoanNRJiNrJ7",
            "ssh-rsa AAAAC3NzaC1lZDI1NTE5AAAAIKnMDC5DZxn0yitSCYVm0RSkfPHcLnpVoanNRJiNrJ7D",
            &format!("command=\"rm -rf /\" {ADA_KEY}"),
            &format!("{ADA_KEY}\n{ADA_KEY}"),
            "-----BEGIN OPENSSH PRIVATE KEY-----",
        ] {
            assert!(
                matches!(parse_public_key(line), Err(AddKeyError::Invalid)),
                "{line:?} was accepted"
            );
        }
    }

    #[tokio::test]
    async fn a_key_belongs_to_one_user() {
        let db = test_db().await;
        let ada = test_user(&db, "ada").await;
        let bob = test_user(&db, "bob").await;

        let key = add_key(&db, ada.id, "", ADA_KEY, Utc::now()).await.unwrap();
        assert_eq!(key.name, "ada@laptop");
        assert_eq!(key.user_id, ada.id);

        for user in [&ada, &bob] {
            let err = add_key(&db, user.id, "again", ADA_KEY, Utc::now()).await.unwrap_err();
            assert!(matches!(err, AddKeyError::Taken), "{err:?}");
        }

        let found = user_for_fingerprint(&db, &key.fingerprint).await.unwrap();
        assert_eq!(found.map(|user| user.id), Some(ada.id));
        assert_eq!(user_for_fingerprint(&db, "SHA256:nope").await.unwrap(), None);

        record_use(&db, &key.fingerprint, Utc::now()).await.unwrap();
        let keys = keys_of_user(&db, ada.id).await.unwrap();
        assert!(keys[0].last_used_at.is_some());
        assert!(keys_of_user(&db, bob.id).await.unwrap().is_empty());

        // Only the owner can delete it.
        assert!(!delete_key(&db, bob.id, key.id).await.unwrap());
        assert!(delete_key(&db, ada.id, key.id).await.unwrap());
        assert!(keys_of_user(&db, ada.id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn names_default_to_the_type_and_are_limited() {
        let db = test_db().await;
        let ada = test_user(&db, "ada").await;
        let bare = ADA_KEY.rsplit_once(' ').unwrap().0;
        let long = "x".repeat(NAME_MAX + 1);
        let err = add_key(&db, ada.id, &long, bare, Utc::now()).await.unwrap_err();
        assert!(matches!(err, AddKeyError::NameTooLong));
        let key = add_key(&db, ada.id, "  ", bare, Utc::now()).await.unwrap();
        assert_eq!(key.name, "ssh-ed25519");
    }

    #[tokio::test]
    async fn keys_go_with_their_user() {
        let db = test_db().await;
        let ada = test_user(&db, "ada").await;
        let key = add_key(&db, ada.id, "laptop", ADA_KEY, Utc::now()).await.unwrap();
        sqlx::query(r#"DELETE FROM "user" WHERE id = ?"#).bind(ada.id).execute(&db).await.unwrap();
        assert_eq!(user_for_fingerprint(&db, &key.fingerprint).await.unwrap(), None);
    }
}

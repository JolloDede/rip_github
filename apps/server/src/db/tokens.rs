//! Queries for personal access tokens (`access_token`). Callers pass the
//! token's SHA-256 hex (`handlers::auth::hash_token`), never the token itself.

use chrono::{DateTime, Utc};

use super::Db;
use super::models::{AccessToken, User};

pub async fn create_token(
    db: &Db,
    user_id: i64,
    name: &str,
    token_hash: &str,
    now: DateTime<Utc>,
) -> sqlx::Result<AccessToken> {
    sqlx::query_as(
        "INSERT INTO access_token (user_id, name, token_hash, created_at) VALUES (?, ?, ?, ?) RETURNING *",
    )
    .bind(user_id)
    .bind(name)
    .bind(token_hash)
    .bind(now)
    .fetch_one(db)
    .await
}

/// `user_id`'s tokens, newest first.
pub async fn tokens_of(db: &Db, user_id: i64) -> sqlx::Result<Vec<AccessToken>> {
    sqlx::query_as("SELECT * FROM access_token WHERE user_id = ? ORDER BY created_at DESC, id DESC")
        .bind(user_id)
        .fetch_all(db)
        .await
}

/// Deletes token `id` if it belongs to `user_id`. Returns whether it did.
pub async fn delete_token(db: &Db, user_id: i64, id: i64) -> sqlx::Result<bool> {
    let result = sqlx::query("DELETE FROM access_token WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(user_id)
        .execute(db)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// The user token `token_hash` belongs to, recording `now` as its last use.
pub async fn user_for_token(
    db: &Db,
    token_hash: &str,
    now: DateTime<Utc>,
) -> sqlx::Result<Option<User>> {
    let Some((user_id,)): Option<(i64,)> = sqlx::query_as(
        "UPDATE access_token SET last_used_at = ? WHERE token_hash = ? RETURNING user_id",
    )
    .bind(now)
    .bind(token_hash)
    .fetch_optional(db)
    .await?
    else {
        return Ok(None);
    };
    sqlx::query_as(r#"SELECT * FROM "user" WHERE id = ?"#)
        .bind(user_id)
        .fetch_optional(db)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{test_db, test_user};

    #[tokio::test]
    async fn tokens_belong_to_one_user() {
        let db = test_db().await;
        let ada = test_user(&db, "ada").await;
        let bob = test_user(&db, "bob").await;
        let now = Utc::now();

        let token = create_token(&db, ada.id, "laptop", "h1", now).await.unwrap();
        assert_eq!(token.last_used_at, None);
        assert!(create_token(&db, bob.id, "dup", "h1", now).await.is_err(), "hashes are unique");

        assert_eq!(user_for_token(&db, "h1", now).await.unwrap().unwrap().id, ada.id);
        assert!(user_for_token(&db, "missing", now).await.unwrap().is_none());
        let tokens = tokens_of(&db, ada.id).await.unwrap();
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].last_used_at, Some(now));
        assert!(tokens_of(&db, bob.id).await.unwrap().is_empty());

        assert!(!delete_token(&db, bob.id, token.id).await.unwrap(), "not bob's token");
        assert!(delete_token(&db, ada.id, token.id).await.unwrap());
        assert!(user_for_token(&db, "h1", now).await.unwrap().is_none());
    }
}

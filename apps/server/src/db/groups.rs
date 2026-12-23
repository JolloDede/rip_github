//! Groups of repositories. A group belongs to the user who made it; the
//! repositories in it can belong to anyone.
//!
//! These queries do no access checks, and the lists hold private rows. Pass a
//! group through `access::may_see_group` and each repository through
//! `access::decide` before showing it.

use chrono::{DateTime, Utc};
use rip_api::Visibility;
use sqlx::FromRow;

use super::{
    Db,
    models::RepoGroup,
    repos::OwnedRepo,
};

/// A group with its owner's username.
#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct OwnedGroup {
    #[sqlx(flatten)]
    pub group: RepoGroup,
    pub owner_username: String,
}

/// Stores a group. `None` when the owner already has one by that name,
/// ignoring case.
pub async fn create(
    db: &Db,
    owner_id: i64,
    name: &str,
    description: &str,
    visibility: Visibility,
    now: DateTime<Utc>,
) -> sqlx::Result<Option<RepoGroup>> {
    let group = sqlx::query_as(
        "INSERT INTO repo_group (owner_id, name, description, visibility, created_at)
         VALUES (?, ?, ?, ?, ?) RETURNING *",
    )
    .bind(owner_id)
    .bind(name)
    .bind(description)
    .bind(visibility)
    .bind(now)
    .fetch_one(db)
    .await;
    match group {
        Ok(group) => Ok(Some(group)),
        Err(err) if err.as_database_error().is_some_and(|e| e.is_unique_violation()) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Every group, private ones included, by name.
pub async fn all(db: &Db) -> sqlx::Result<Vec<OwnedGroup>> {
    sqlx::query_as(
        r#"SELECT repo_group.*, "user".username AS owner_username
           FROM repo_group JOIN "user" ON "user".id = repo_group.owner_id
           ORDER BY repo_group.name COLLATE NOCASE, repo_group.id"#,
    )
    .fetch_all(db)
    .await
}

/// The group `name` of user `owner`, both compared without case.
pub async fn find(db: &Db, owner: &str, name: &str) -> sqlx::Result<Option<OwnedGroup>> {
    sqlx::query_as(
        r#"SELECT repo_group.*, "user".username AS owner_username
           FROM repo_group JOIN "user" ON "user".id = repo_group.owner_id
           WHERE "user".username = ? COLLATE NOCASE AND repo_group.name = ? COLLATE NOCASE"#,
    )
    .bind(owner)
    .bind(name)
    .fetch_optional(db)
    .await
}

/// Deletes the group. Its repositories stay.
pub async fn delete(db: &Db, group_id: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM repo_group WHERE id = ?")
        .bind(group_id)
        .execute(db)
        .await?;
    Ok(())
}

/// The group's repositories, private ones included, by owner and name.
pub async fn repos(db: &Db, group_id: i64) -> sqlx::Result<Vec<OwnedRepo>> {
    sqlx::query_as(
        r#"SELECT repo.*, "user".username AS owner_username
           FROM repo_group_member
           JOIN repo ON repo.id = repo_group_member.repo_id
           JOIN "user" ON "user".id = repo.owner_id
           WHERE repo_group_member.group_id = ?
           ORDER BY "user".username COLLATE NOCASE, repo.name COLLATE NOCASE"#,
    )
    .bind(group_id)
    .fetch_all(db)
    .await
}

/// Puts a repository in the group. Adding it again changes nothing.
pub async fn add_repo(db: &Db, group_id: i64, repo_id: i64, now: DateTime<Utc>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO repo_group_member (group_id, repo_id, added_at) VALUES (?, ?, ?)
         ON CONFLICT (group_id, repo_id) DO NOTHING",
    )
    .bind(group_id)
    .bind(repo_id)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn remove_repo(db: &Db, group_id: i64, repo_id: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM repo_group_member WHERE group_id = ? AND repo_id = ?")
        .bind(group_id)
        .bind(repo_id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn set_visibility(db: &Db, group_id: i64, visibility: Visibility) -> sqlx::Result<()> {
    sqlx::query("UPDATE repo_group SET visibility = ? WHERE id = ?")
        .bind(visibility)
        .bind(group_id)
        .execute(db)
        .await?;
    Ok(())
}

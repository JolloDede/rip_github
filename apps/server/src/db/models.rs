//! Row types for the tables in `migrations/`. Field names match column names,
//! so `sqlx::query_as::<_, Repo>("SELECT * FROM repo")` maps directly.

use chrono::{DateTime, Utc};
use rip_api::Visibility;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

/// A bare git repository on disk. The API shows it as a `rip_api::RepoInfo`,
/// which also needs the owner's username.
#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct Repo {
    pub id: i64,
    /// Passes `rip_api::validate_repo_name`; unique per owner, ignoring case.
    pub name: String,
    /// Absolute path of the bare repository, from `rip_api::repo_disk_path`. Unique.
    pub path: String,
    pub remote_url: Option<String>,
    pub created_at: DateTime<Utc>,
    /// `None` only for repositories that existed before repositories had owners.
    pub owner_id: Option<i64>,
    pub description: String,
    pub visibility: Visibility,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub e_mail: String,
    pub created_at: DateTime<Utc>,
    pub last_login: Option<DateTime<Utc>>,
    pub role: String,
    /// Argon2 PHC string. `None` for users who only sign in through an OAuth provider.
    #[serde(skip_serializing, default)]
    pub password_hash: Option<String>,
}

/// A link between a user and an account at an OAuth provider, such as GitHub.
#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct OauthAccount {
    pub id: i64,
    pub user_id: i64,
    pub provider: String,
    pub provider_account_id: String,
    pub provider_username: Option<String>,
    pub provider_e_mail: Option<String>,
    #[serde(skip_serializing, default)]
    pub access_token: Option<String>,
    #[serde(skip_serializing, default)]
    pub refresh_token: Option<String>,
    pub token_expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A logged-in browser session. Only the SHA-256 of the cookie's token is stored.
#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Session {
    pub token_hash: String,
    pub user_id: i64,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct Author {
    pub id: i64,
    pub user_id: Option<i64>,
    pub e_mail: String,
    pub name: String,
}

/// A commit of one repository. The same hash can be stored for several
/// repositories, once each; `(repo_id, hash_id)` is unique.
#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct CommitMeta {
    pub id: i64,
    pub hash_id: String,
    pub author: String,
    pub message: String,
    pub timestamp: DateTime<Utc>,
    pub refs: Option<String>,
    pub repo_id: i64,
    pub author_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct Issue {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub status: String,
    pub priority: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub assignee_id: Option<i64>,
    pub reporter_id: i64,
    pub repo_id: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct Branch {
    pub id: i64,
    pub repo_id: i64,
    pub name: String,
    pub is_default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct Tag {
    pub id: i64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct CommitTag {
    pub tag_id: i64,
    /// `commit_meta.id`.
    pub commit_id: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct IssueComment {
    pub id: i64,
    pub issue_id: i64,
    pub author_id: i64,
    pub body: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct CommitIssue {
    pub issue_id: i64,
    /// `commit_meta.id`.
    pub commit_id: i64,
    pub relation_type: String,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct IssueEvent {
    pub id: i64,
    pub issue_id: i64,
    pub event_type: String,
    pub created_at: DateTime<Utc>,
    pub actor_id: Option<i64>,
    pub comment_id: Option<i64>,
    /// `commit_meta.id`.
    pub commit_id: Option<i64>,
    pub from_status: Option<String>,
    pub to_status: Option<String>,
    pub assignee_id: Option<i64>,
}

/// A personal access token, which git can send instead of the password. Only
/// the SHA-256 of the token is stored.
#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct AccessToken {
    pub id: i64,
    pub user_id: i64,
    /// What the user called it, such as "laptop".
    pub name: String,
    pub token_hash: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

/// A public key a user signs in to the git SSH server with, see `db::ssh_keys`.
#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct SshKey {
    pub id: i64,
    pub user_id: i64,
    pub name: String,
    /// The OpenSSH line without the comment, for example `ssh-ed25519 AAAA...`.
    pub public_key: String,
    /// `SHA256:<base64>`, as `ssh-keygen -l` prints it. Unique.
    pub fingerprint: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

/// A named group of repositories, see `db::groups`.
#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct RepoGroup {
    pub id: i64,
    pub owner_id: i64,
    /// Follows the repository name rules; unique per owner, ignoring case.
    pub name: String,
    pub description: String,
    /// A private group is seen by its owner only, like a private repository.
    pub visibility: Visibility,
    pub created_at: DateTime<Utc>,
}

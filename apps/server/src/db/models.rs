//! Row types for the tables in `migrations/`. Field names match column names,
//! so `sqlx::query_as::<_, Repo>("SELECT * FROM repo")` maps directly.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct Repo {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub remote_url: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub e_mail: String,
    pub created_at: DateTime<Utc>,
    pub last_login: Option<DateTime<Utc>>,
    pub role: String,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct Author {
    pub id: i64,
    pub user_id: Option<i64>,
    pub e_mail: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct CommitMeta {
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
    pub commit_hash_id: String,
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
    pub commit_hash_id: String,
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
    pub commit_hash_id: Option<String>,
    pub from_status: Option<String>,
    pub to_status: Option<String>,
    pub assignee_id: Option<i64>,
}

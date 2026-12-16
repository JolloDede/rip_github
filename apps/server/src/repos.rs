//! Creating repositories: the one function both the JSON API handler and the
//! HTML form handler call, so they cannot drift apart.
//!
//! The types it speaks in live in `rip_api` (see `rip_api::repo`).

use std::path::Path;

use rip_api::{CreateRepoError, CreateRepoRequest, RepoInfo, repo_page};

use crate::db::{
    Db,
    models::{Repo, User},
};

/// Why [`create_repo`] did not create a repository.
#[derive(Debug)]
pub enum CreateRepoFailure {
    /// The request broke a rule; show it to the user (`err.status()`, `err.field()`, `err.to_string()`).
    Rejected(CreateRepoError),
    /// Database or filesystem trouble. Log it and answer `500` / `ApiErrorBody::internal()`.
    Internal(anyhow::Error),
}

impl From<CreateRepoError> for CreateRepoFailure {
    fn from(err: CreateRepoError) -> Self {
        CreateRepoFailure::Rejected(err)
    }
}

/// Creates repository `req.name` for `owner`.
///
/// 1. `req.normalized()`, then `validate()`; a broken rule is `Rejected`.
/// 2. Insert the `repo` row (owner_id, name, description, visibility,
///    path = absolute `repo_disk_path(repos_root, &owner.username, &name)`,
///    created_at = now). A unique violation on `repo_owner_name_unique` is
///    `Rejected(NameTaken)`.
/// 3. `git init --bare` at that path (creating parent directories). If it
///    fails, the row is not kept: do 2 and 3 in one transaction, committing
///    only after the init succeeds.
///
/// Returns the stored row.
pub async fn create_repo(
    db: &Db,
    repos_root: &Path,
    owner: &User,
    req: CreateRepoRequest,
) -> Result<Repo, CreateRepoFailure> {
    let req = req.normalized();
    req.validate()?;
    let _ = (db, repos_root, owner);
    todo!("implemented by the backend step of the create-repository feature")
}

/// The API view of `repo`, whose owner is `owner_username`.
pub fn repo_info(repo: &Repo, owner_username: &str) -> RepoInfo {
    RepoInfo {
        id: repo.id,
        owner: owner_username.to_string(),
        name: repo.name.clone(),
        description: repo.description.clone(),
        visibility: repo.visibility,
        html_path: repo_page(owner_username, &repo.name),
        created_at: repo.created_at,
    }
}

//! A read-only code browser over the bare repositories the server hosts,
//! built on [`gix`].
//!
//! [`Browser`] finds the repositories under the repositories root
//! (`<root>/<owner>/<name>.git`, see [`rip_api::repo_disk_path`]) and opens
//! them as a [`Repo`]. A [`Repo`] answers everything a code browser page needs:
//!
//! * branches and tags, and which branch `HEAD` points at;
//! * the entries of a directory at any revision ([`Repo::tree`]);
//! * a file's content at any revision, text or binary ([`Repo::file`]);
//! * the README of a directory ([`Repo::readme`]);
//! * the commit log, optionally only commits touching a path ([`Repo::log`]);
//! * one commit's details ([`Repo::commit`]).
//!
//! Every value returned is owned plain data (strings, ids, dates), so a
//! template can render it without touching `gix`.
//!
//! A revision (`rev`) is anything `git rev-parse` understands that leads to a
//! commit: a branch or tag name, a full or abbreviated hash, `HEAD~2`, ...
//! Paths are `/`-separated and relative to the repository root; `""` is the root.

mod error;
mod repo;
mod types;

use std::{
    fs,
    path::{Path, PathBuf},
};

pub use error::{Error, Result};
pub use repo::{MAX_FILE_SIZE, Repo};
pub use types::*;

/// Finds and opens the bare repositories under one root directory.
#[derive(Clone, Debug)]
pub struct Browser {
    root: PathBuf,
}

impl Browser {
    /// A browser over `root`, laid out as `<root>/<owner>/<name>.git`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// A browser over [`rip_api::repos_root`], the root the server creates repositories in.
    pub fn from_env() -> Self {
        Self::new(rip_api::repos_root())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Every `<owner>/<name>.git` directory under the root, sorted by owner
    /// then name. A missing root is an empty list. Directories that are not
    /// named `*.git` are skipped; whether each one really is a repository is
    /// only checked by [`open`](Self::open).
    pub fn list(&self) -> Result<Vec<RepoRef>> {
        let mut repos = Vec::new();
        let owners = match fs::read_dir(&self.root) {
            Ok(owners) => owners,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(repos),
            Err(err) => return Err(err.into()),
        };
        for owner in owners {
            let owner = owner?;
            if !owner.file_type()?.is_dir() {
                continue;
            }
            let Some(owner_name) = owner.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            for repo in fs::read_dir(owner.path())? {
                let repo = repo?;
                if !repo.file_type()?.is_dir() {
                    continue;
                }
                let file_name = repo.file_name();
                let Some(name) = file_name.to_str().and_then(|n| n.strip_suffix(".git")) else {
                    continue;
                };
                if name.is_empty() {
                    continue;
                }
                repos.push(RepoRef {
                    owner: owner_name.clone(),
                    name: name.to_owned(),
                    path: repo.path(),
                });
            }
        }
        repos.sort_by(|a, b| (&a.owner, &a.name).cmp(&(&b.owner, &b.name)));
        Ok(repos)
    }

    /// Opens `<root>/<owner>/<name>.git`. Names that could step outside the
    /// root (empty, `.`/`..`-prefixed, or containing a path separator) are
    /// refused as [`Error::RepoNotFound`], so names straight from a URL are safe.
    pub fn open(&self, owner: &str, name: &str) -> Result<Repo> {
        if !is_plain_name(owner) || !is_plain_name(name) {
            return Err(Error::RepoNotFound);
        }
        let path = rip_api::repo_disk_path(&self.root, owner, name);
        if !path.is_dir() {
            return Err(Error::RepoNotFound);
        }
        Repo::open(path)
    }
}

/// One path component that stays inside its parent directory.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', '\0'])
}

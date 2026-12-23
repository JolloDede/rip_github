//! Everything the server and the git hooks have to agree on: where the API
//! lives, how to reach it, and the JSON bodies they send each other.
//!
//! The server mounts its API router at [`API_PREFIX`] and each endpoint at its
//! route const; the hooks build their URLs from the same consts, so a path
//! only ever changes in one place.

use std::env;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub mod repo;
pub use repo::*;

/// Where the server nests its API router.
pub const API_PREFIX: &str = "/api";

/// `POST`: record a pushed commit, body is a [`NewCommit`]. Relative to [`API_PREFIX`].
///
/// Only the git hooks call it, so instead of a session cookie it needs the
/// shared secret from [`HOOK_SECRET_ENV`] as `Authorization: Bearer <secret>`.
/// Answers `201` when the commit was stored, `200` when it already was, or an
/// [`ApiErrorBody`]: `401 bad_hook_secret`, `404 repo_not_found`,
/// `422 invalid_hash`, `400`/`415`/`422 invalid_body`, `503 hook_secret_unset`
/// (the server has no secret configured, so it accepts no commits), `500 internal`.
pub const COMMITS_ROUTE: &str = "/commits";

/// `POST`: record many pushed commits at once, body is a JSON array of
/// [`NewCommit`]. Relative to [`API_PREFIX`].
///
/// Takes the same secret as [`COMMITS_ROUTE`] and answers with the same errors.
/// All commits are stored or, on an error, none. `200` with a [`BatchStored`].
/// The body may be at most 2 MB, so the hook splits a long history.
pub const COMMITS_BATCH_ROUTE: &str = "/commits/batch";

/// Answer of [`COMMITS_BATCH_ROUTE`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchStored {
    /// Commits that are new; the server already had the rest.
    pub created: usize,
}

/// Env var holding the secret the server and the git hooks share, so nobody
/// else can post commits. Both sides must see the same value; the server
/// refuses every commit while it is unset or empty.
pub const HOOK_SECRET_ENV: &str = "RIP_HOOK_SECRET";

/// The hook secret from [`HOOK_SECRET_ENV`], trimmed; `None` when unset or empty.
pub fn hook_secret() -> Option<String> {
    env::var(HOOK_SECRET_ENV)
        .ok()
        .map(|secret| secret.trim().to_string())
        .filter(|secret| !secret.is_empty())
}

/// Port the server listens on when [`API_PORT_ENV`] is not set.
pub const DEFAULT_API_PORT: u16 = 8080;

/// Env var holding the port the server listens on.
pub const API_PORT_ENV: &str = "API_PORT";

/// Env var a hook reads to find the server, for example `http://git.example.com:8080`.
/// When it is not set, hooks use `http://127.0.0.1:<API_PORT or DEFAULT_API_PORT>`.
pub const SERVER_URL_ENV: &str = "RIP_SERVER_URL";

/// The port the server should listen on, from [`API_PORT_ENV`] or [`DEFAULT_API_PORT`].
pub fn api_port() -> String {
    env::var(API_PORT_ENV).unwrap_or_else(|_| DEFAULT_API_PORT.to_string())
}

/// Port the git SSH server listens on when [`SSH_PORT_ENV`] is not set.
pub const DEFAULT_SSH_PORT: u16 = 2222;

/// Env var holding the port the git SSH server listens on. Set it to an empty
/// string to turn SSH off.
pub const SSH_PORT_ENV: &str = "RIP_SSH_PORT";

/// The port the git SSH server should listen on, from [`SSH_PORT_ENV`] or
/// [`DEFAULT_SSH_PORT`]; `None` when the variable is set but empty, which
/// turns SSH off.
pub fn ssh_port() -> Option<String> {
    match env::var(SSH_PORT_ENV) {
        Ok(port) if port.trim().is_empty() => None,
        Ok(port) => Some(port.trim().to_string()),
        Err(_) => Some(DEFAULT_SSH_PORT.to_string()),
    }
}

/// Env var holding the path of the SSH server's private host key.
pub const SSH_HOST_KEY_ENV: &str = "RIP_SSH_HOST_KEY";

/// Used when [`SSH_HOST_KEY_ENV`] is not set, relative to the server's working
/// directory. The server generates an ed25519 key there on first start.
pub const DEFAULT_SSH_HOST_KEY: &str = "data/ssh_host_ed25519_key";

/// The host key path from [`SSH_HOST_KEY_ENV`] or [`DEFAULT_SSH_HOST_KEY`].
pub fn ssh_host_key_path() -> std::path::PathBuf {
    env::var_os(SSH_HOST_KEY_ENV)
        .filter(|path| !path.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(DEFAULT_SSH_HOST_KEY))
}

/// The server's base URL, without a trailing slash, as a hook should reach it.
pub fn server_url() -> String {
    env::var(SERVER_URL_ENV)
        .map(|url| url.trim_end_matches('/').to_string())
        .unwrap_or_else(|_| format!("http://127.0.0.1:{}", api_port()))
}

/// Full URL of an API route, for example `api_url("http://localhost:8080", COMMITS_ROUTE)`.
pub fn api_url(server_url: &str, route: &str) -> String {
    format!("{server_url}{API_PREFIX}{route}")
}

/// A commit that was pushed, as the post-receive hook sends it to [`COMMITS_ROUTE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewCommit {
    /// Path of the bare repository on the server, matches `repo.path`.
    pub repo_path: String,
    pub hash_id: String,
    pub author_name: String,
    pub author_email: String,
    pub message: String,
    /// Author date.
    pub timestamp: DateTime<Utc>,
    /// The ref the push updated, for example `refs/heads/main`.
    pub ref_name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_url_joins_prefix_and_route() {
        assert_eq!(
            api_url("http://127.0.0.1:8080", COMMITS_ROUTE),
            "http://127.0.0.1:8080/api/commits"
        );
    }

    #[test]
    fn new_commit_round_trips_through_json() {
        let commit = NewCommit {
            repo_path: "/srv/git/rip_git.git".into(),
            hash_id: "0545934ee7c995916b90433cf1018178f1035249".into(),
            author_name: "Ada".into(),
            author_email: "ada@example.com".into(),
            message: "test\n".into(),
            timestamp: DateTime::parse_from_rfc3339("2026-12-15T20:15:21+01:00")
                .unwrap()
                .to_utc(),
            ref_name: "refs/heads/main".into(),
        };
        let json = serde_json::to_string(&commit).unwrap();
        assert_eq!(serde_json::from_str::<NewCommit>(&json).unwrap(), commit);
    }
}

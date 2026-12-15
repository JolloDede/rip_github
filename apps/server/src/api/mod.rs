use std::fmt::format;

use axum::{
    Router,
    extract::{Path, Request},
    http::Method,
    response::IntoResponse,
};

/// Mounted at `rip_api::API_PREFIX`. Routes come from the `rip_api` consts so the
/// git hooks call the same paths, e.g. `rip_api::COMMITS_ROUTE` (POST a
/// `rip_api::NewCommit`, sent by the post-receive hook, not implemented yet).
pub fn api_handler() -> Router<crate::AppState> {
    Router::new()
}

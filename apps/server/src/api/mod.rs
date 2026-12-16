use axum::{Router, routing::post};

mod repos;

/// Mounted at `rip_api::API_PREFIX`. Routes come from the `rip_api` consts so the
/// git hooks call the same paths, e.g. `rip_api::COMMITS_ROUTE` (POST a
/// `rip_api::NewCommit`, sent by the post-receive hook, not implemented yet).
pub fn api_handler() -> Router<crate::AppState> {
    Router::new().route(rip_api::REPOS_ROUTE, post(repos::create))
}

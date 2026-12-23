use axum::{
    Json, Router,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use rip_api::ApiErrorBody;

mod commits;
mod repos;

/// Mounted at `rip_api::API_PREFIX`. Routes come from the `rip_api` consts so the
/// git hooks call the same paths.
pub fn api_handler() -> Router<crate::AppState> {
    Router::new()
        .route(rip_api::REPOS_ROUTE, post(repos::create))
        .route(rip_api::COMMITS_ROUTE, post(commits::create))
        .route(rip_api::COMMITS_BATCH_ROUTE, post(commits::create_batch))
}

/// The JSON error every API route answers with.
fn api_error(status: StatusCode, body: ApiErrorBody) -> Response {
    (status, Json(body)).into_response()
}

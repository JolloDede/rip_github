//! `POST {API_PREFIX}{REPOS_ROUTE}`: create a repository for the logged-in user.

use axum::{
    Json,
    extract::{FromRequestParts, OptionalFromRequestParts, State, rejection::JsonRejection},
    http::{StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use rip_api::{ApiErrorBody, CreateRepoRequest};

use crate::{
    AppState,
    db::models::User,
    handlers::CurrentUser,
    repos::{CreateRepoFailure, create_repo, repo_info},
};

/// The logged-in user, for JSON routes: answers `401` with
/// [`ApiErrorBody::unauthenticated`] instead of redirecting to the login page.
pub struct ApiUser(pub User);

impl FromRequestParts<AppState> for ApiUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        match <CurrentUser as OptionalFromRequestParts<AppState>>::from_request_parts(parts, state)
            .await
        {
            Ok(Some(CurrentUser(user))) => Ok(ApiUser(user)),
            Ok(None) => Err(api_error(
                StatusCode::UNAUTHORIZED,
                ApiErrorBody::unauthenticated(),
            )),
            // The session lookup already logged the cause.
            Err(_) => Err(api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                ApiErrorBody::internal(),
            )),
        }
    }
}

/// `201` with the new [`rip_api::RepoInfo`] and `Location: /{owner}/{name}`;
/// `401`, `409`, `422` or `500` with an [`ApiErrorBody`]. A body that is not a
/// JSON `CreateRepoRequest` gets the status axum picks for it (`400`, `415`
/// or `422`) with code `invalid_body`.
pub async fn create(
    State(state): State<AppState>,
    ApiUser(user): ApiUser,
    body: Result<Json<CreateRepoRequest>, JsonRejection>,
) -> Response {
    let req = match body {
        Ok(Json(req)) => req,
        Err(rejection) => {
            return api_error(
                rejection.status(),
                ApiErrorBody {
                    code: "invalid_body".into(),
                    message: rejection.body_text(),
                    field: None,
                },
            );
        }
    };

    match create_repo(&state.db, &state.repos_root, &user, req).await {
        Ok(repo) => {
            let info = repo_info(&repo, &user.username);
            (
                StatusCode::CREATED,
                [(header::LOCATION, info.html_path.clone())],
                Json(info),
            )
                .into_response()
        }
        Err(CreateRepoFailure::Rejected(err)) => api_error(
            StatusCode::from_u16(err.status()).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY),
            err.into(),
        ),
        Err(CreateRepoFailure::Internal(err)) => {
            tracing::error!("creating repository for {}: {err:#}", user.username);
            api_error(StatusCode::INTERNAL_SERVER_ERROR, ApiErrorBody::internal())
        }
    }
}

fn api_error(status: StatusCode, body: ApiErrorBody) -> Response {
    (status, Json(body)).into_response()
}

#[cfg(test)]
mod tests {
    use axum::{
        Router,
        body::{Body, to_bytes},
        http::Request,
    };
    use rip_api::{API_PREFIX, REPOS_ROUTE, RepoInfo, Visibility};
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use crate::{
        api::api_handler,
        db::Db,
        test_util::{TempDir, session_cookie, test_db, test_user},
    };

    use super::*;

    struct Setup {
        app: Router,
        db: Db,
        root: TempDir,
        cookie: String,
    }

    async fn setup() -> Setup {
        let db = test_db().await;
        let root = TempDir::new();
        let user = test_user(&db, "ada").await;
        let cookie = session_cookie(&db, &user).await;
        let app = Router::new()
            .nest(API_PREFIX, api_handler())
            .with_state(AppState {
                db: db.clone(),
                repos_root: root.path().to_path_buf(),
            });
        Setup {
            app,
            db,
            root,
            cookie,
        }
    }

    async fn post(
        app: &Router,
        cookie: Option<&str>,
        body: &str,
    ) -> (StatusCode, Option<String>, Value) {
        let mut request = Request::post(format!("{API_PREFIX}{REPOS_ROUTE}"))
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let location = response
            .headers()
            .get(header::LOCATION)
            .map(|value| value.to_str().unwrap().to_string());
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, location, serde_json::from_slice(&bytes).unwrap())
    }

    async fn repo_count(db: &Db) -> i64 {
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM repo")
            .fetch_one(db)
            .await
            .unwrap();
        count
    }

    #[tokio::test]
    async fn created_answers_201_with_repo_info() {
        let s = setup().await;
        let body = json!({"name": "rip_git", "description": "A git host", "visibility": "private"});
        let (status, location, json) = post(&s.app, Some(&s.cookie), &body.to_string()).await;

        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(location.as_deref(), Some("/ada/rip_git"));
        let info: RepoInfo = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(info.owner, "ada");
        assert_eq!(info.name, "rip_git");
        assert_eq!(info.description, "A git host");
        assert_eq!(info.visibility, Visibility::Private);
        assert_eq!(info.html_path, "/ada/rip_git");
        assert!(
            json.get("path").is_none(),
            "disk path must not leak: {json}"
        );
        assert!(s.root.path().join("ada/rip_git.git/HEAD").is_file());
        assert_eq!(repo_count(&s.db).await, 1);
    }

    #[tokio::test]
    async fn logged_out_answers_401_json() {
        let s = setup().await;
        let expected = serde_json::to_value(ApiErrorBody::unauthenticated()).unwrap();

        let (status, _, json) = post(&s.app, None, r#"{"name":"rip_git"}"#).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(json, expected);

        // An unknown session token is the same as none.
        let (status, _, json) = post(&s.app, Some("rip_session=bogus"), r#"{"name":"x"}"#).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(json, expected);

        // Authentication is checked before the body is looked at.
        let (status, _, _) = post(&s.app, None, "not json").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        assert_eq!(repo_count(&s.db).await, 0);
    }

    #[tokio::test]
    async fn duplicate_name_answers_409() {
        let s = setup().await;
        let (status, _, _) = post(&s.app, Some(&s.cookie), r#"{"name":"rip_git"}"#).await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, location, json) = post(&s.app, Some(&s.cookie), r#"{"name":"RIP_git"}"#).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(location, None);
        assert_eq!(json["code"], "name_taken");
        assert_eq!(json["field"], "name");
        assert_eq!(repo_count(&s.db).await, 1);
    }

    #[tokio::test]
    async fn invalid_request_answers_422() {
        let s = setup().await;

        let (status, _, json) = post(&s.app, Some(&s.cookie), r#"{"name":"bad name"}"#).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            json,
            serde_json::to_value(ApiErrorBody::from(
                rip_api::CreateRepoError::NameInvalidChars
            ))
            .unwrap()
        );

        // Missing fields default, so an empty object is an empty name.
        let (status, _, json) = post(&s.app, Some(&s.cookie), "{}").await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(json["code"], "name_empty");

        let long =
            json!({"name": "ok", "description": "d".repeat(rip_api::REPO_DESCRIPTION_MAX + 1)});
        let (status, _, json) = post(&s.app, Some(&s.cookie), &long.to_string()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(json["code"], "description_too_long");
        assert_eq!(json["field"], "description");

        assert_eq!(repo_count(&s.db).await, 0);
    }

    #[tokio::test]
    async fn malformed_body_answers_json_error() {
        let s = setup().await;

        let (status, _, json) = post(&s.app, Some(&s.cookie), "not json").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json["code"], "invalid_body");

        let (status, _, json) = post(
            &s.app,
            Some(&s.cookie),
            r#"{"name":"x","visibility":"secret"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(json["code"], "invalid_body");

        assert_eq!(repo_count(&s.db).await, 0);
    }
}

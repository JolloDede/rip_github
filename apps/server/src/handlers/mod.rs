use axum::{
    Router,
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use rip_templating::html;

mod auth;
mod layout;
mod repo;
mod style;

pub use auth::CurrentUser;
use layout::page;

use crate::{AppState, repos};

pub fn router() -> Router<crate::AppState> {
    Router::new()
        .route("/", get(home))
        .route(layout::STYLESHEET, get(stylesheet))
        .route(
            "/test",
            get(|| async {
                html!(
                    h1 {
                        "Test"
                    }
                )
            }),
        )
        .merge(auth::router())
        .merge(repo::router())
}

/// The landing page: for a signed-in user, their repositories as cards
/// (see [`repo::repo_list`]); otherwise links to sign in or register.
async fn home(State(state): State<AppState>, user: Option<CurrentUser>) -> Response {
    let user = user.map(|CurrentUser(user)| user);
    let user = user.as_ref();
    let repos = match user {
        Some(user) => match repos::repos_owned_by(&state.db, user.id).await {
            Ok(repos) => repos,
            Err(err) => {
                tracing::error!("listing repositories of {}: {err}", user.username);
                return (StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong").into_response();
            }
        },
        None => Vec::new(),
    };
    page(user, html! {
        h1 { class: style::H1, "rip_git" }
        if let Some(user) = user {
            p {
                class: style::MUTED,
                "Welcome back, "
                strong { class: "text-ink", {user.username.as_str()} }
                "."
            }
            {repo::repo_list(&user.username, &repos)}
        } else {
            p {
                class: style::MUTED,
                a { class: style::LINK, href: "/login", "Sign in" }
                " or "
                a { class: style::LINK, href: "/register", "create an account" }
            }
        }
    })
    .into_response()
}

/// The Tailwind build of `assets/index.css`. It is read from disk on every
/// request, so `just css-watch` changes show up on reload without a rebuild.
async fn stylesheet() -> impl IntoResponse {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/output.css");
    match tokio::fs::read_to_string(path).await {
        Ok(css) => (StatusCode::OK, [(header::CONTENT_TYPE, "text/css; charset=utf-8")], css),
        Err(err) => {
            tracing::warn!("{path}: {err}; run `just css` to build the stylesheet");
            (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                "stylesheet not built, run `just css`".to_string(),
            )
        }
    }
}

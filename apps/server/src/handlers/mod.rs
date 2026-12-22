use axum::{
    Router,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use rip_api::user_page;
use rip_templating::html;

mod auth;
mod browse;
mod keys;
mod layout;
mod markdown;
mod repo;
mod style;
mod tokens;

pub use auth::CurrentUser;
pub(crate) use auth::hash_token;
pub(crate) use tokens::looks_like_token;
#[cfg(test)]
pub(crate) use tokens::generate_token;
use layout::page;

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
        .merge(tokens::router())
        .merge(crate::git_http::router())
        .merge(keys::router())
        .merge(browse::router())
}

async fn home(user: Option<CurrentUser>) -> Response {
    let user = user.map(|CurrentUser(user)| user);
    let user = user.as_ref();
    page(user, html! {
        h1 { class: style::H1, "rip_git" }
        if let Some(user) = user {
            p {
                class: style::MUTED,
                "Welcome back, "
                strong { class: "text-ink", {user.username.as_str()} }
                ". Your repositories are on "
                a { class: style::LINK, href: {user_page(&user.username)}, "your profile" }
                "."
            }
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

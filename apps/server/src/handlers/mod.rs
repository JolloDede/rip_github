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
mod clone_urls;
mod groups;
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
        .merge(groups::router())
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

/// The Tailwind build of `assets/index.css`. A release build carries it inside
/// the binary (see `build.rs`), so the binary runs without the source folder. A
/// debug build reads it from disk on every request, so `just css-watch` changes
/// show up on reload without a rebuild.
async fn stylesheet() -> Response {
    let css = if cfg!(debug_assertions) {
        tokio::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/output.css"))
            .await
            .unwrap_or_default()
    } else {
        include_str!(concat!(env!("OUT_DIR"), "/app.css")).to_string()
    };
    if css.is_empty() {
        tracing::warn!("no stylesheet: run `just css`, and build again for a release build");
        return (StatusCode::NOT_FOUND, "stylesheet not built, run `just css`").into_response();
    }
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], css).into_response()
}

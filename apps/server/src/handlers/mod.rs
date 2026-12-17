use axum::{
    Router,
    http::{StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use rip_templating::html;

mod auth;
mod layout;
mod repo;
mod style;

pub use auth::CurrentUser;
use layout::html_layout;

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

async fn home(user: Option<CurrentUser>) -> impl IntoResponse {
    html! {
        html_layout {
            h1 { class: style::H1, "rip_git" }
            if let Some(CurrentUser(user)) = &user {
                p {
                    class: style::MUTED,
                    "Signed in as "
                    strong { class: "text-ink", {user.username.as_str()} }
                }
                div {
                    class: "flex items-center gap-3",
                    a {
                        class: style::BUTTON,
                        href: rip_api::NEW_REPO_PAGE,
                        "New repository"
                    }
                    form {
                        method: "post",
                        action: "/logout",
                        button { class: style::BUTTON_SECONDARY, r#type: "submit", "Sign out" }
                    }
                }
            } else {
                p {
                    class: style::MUTED,
                    a { class: style::LINK, href: "/login", "Sign in" }
                    " or "
                    a { class: style::LINK, href: "/register", "create an account" }
                }
            }
        }
    }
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

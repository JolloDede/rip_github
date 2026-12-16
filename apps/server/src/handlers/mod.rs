use axum::{Router, response::IntoResponse, routing::get};
use rip_templating::html;

mod auth;
mod layout;
mod repo;

pub use auth::CurrentUser;
use layout::html_layout;

pub fn router() -> Router<crate::AppState> {
    Router::new()
        .route("/", get(home))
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
            h1 { "rip_git" }
            if let Some(CurrentUser(user)) = &user {
                p {
                    "Signed in as "
                    strong { {user.username.as_str()} }
                }
                p { a { href: rip_api::NEW_REPO_PAGE, "New repository" } }
                form {
                    method: "post",
                    action: "/logout",
                    button { r#type: "submit", "Sign out" }
                }
            } else {
                p {
                    a { href: "/login", "Sign in" }
                    " or "
                    a { href: "/register", "create an account" }
                }
            }
        }
    }
}

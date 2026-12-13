#![cfg(feature = "axum")]

use axum::{Router, response::IntoResponse, routing::get};
use rip_templating::{Render, html};

fn html_card(children: impl Render) -> impl Render {
    html! { div { class: "card", {children} } }
}

async fn issues() -> impl IntoResponse {
    let issues = vec![String::from("First"), String::from("Second")];
    html! {
        ul {
            for issue in issues {
                html_card { li { {issue} } }
            }
        }
    }
}

#[test]
fn markup_is_an_axum_response() {
    let _router: Router = Router::new().route("/issues", get(issues));
}

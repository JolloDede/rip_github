//! `/settings/keys`: the signed-in user's SSH keys for git over SSH
//! (see `crate::ssh`).
//!
//! `GET` lists them by name, fingerprint and date with a form to add one;
//! `POST` adds the public key line from the form; `POST /settings/keys/{id}/delete`
//! deletes one of the user's own keys. Like the forms in `auth.rs`, the add
//! form is a plain `POST` that also carries `hx-post`: a refused key swaps in
//! just the form with its error, a successful one redirects via `HX-Redirect`.

use axum::{
    Form, Router,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use chrono::Utc;
use rip_templating::{Render, html};
use serde::Deserialize;

use super::{CurrentUser, auth::is_htmx, clone_urls::CloneUrls, layout::page, style};
use crate::{
    AppState,
    db::{
        models::{SshKey, User},
        ssh_keys::{self, AddKeyError},
    },
};

/// The keys page.
pub const KEYS_PAGE: &str = "/settings/keys";
const DELETE_ROUTE: &str = "/settings/keys/{id}/delete";

fn delete_url(id: i64) -> String {
    format!("{KEYS_PAGE}/{id}/delete")
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route(KEYS_PAGE, get(keys_page).post(add_key))
        .route(DELETE_ROUTE, post(delete_key))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct AddKeyForm {
    name: String,
    public_key: String,
}

async fn keys_page(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    headers: HeaderMap,
) -> Response {
    match ssh_keys::keys_of_user(&state.db, user.id).await {
        Ok(keys) => keys_page_markup(&headers, &user, &keys, &AddKeyForm::default(), None).into_response(),
        Err(err) => internal_error(err),
    }
}

async fn add_key(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    headers: HeaderMap,
    Form(form): Form<AddKeyForm>,
) -> Response {
    let error = match ssh_keys::add_key(&state.db, user.id, &form.name, &form.public_key, Utc::now()).await {
        Ok(_) => return redirect(&headers),
        Err(AddKeyError::Db(err)) => return internal_error(err),
        Err(err) => err.to_string(),
    };
    if is_htmx(&headers) {
        // htmx only swaps 2xx responses, so the bare form goes back with a 200.
        return Html(add_key_form(&form, Some(&error)).render()).into_response();
    }
    match ssh_keys::keys_of_user(&state.db, user.id).await {
        Ok(keys) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            keys_page_markup(&headers, &user, &keys, &form, Some(&error)),
        )
            .into_response(),
        Err(err) => internal_error(err),
    }
}

async fn delete_key(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    match ssh_keys::delete_key(&state.db, user.id, id).await {
        Ok(true) => redirect(&headers),
        // Someone else's key, or none: the same answer either way.
        Ok(false) => (
            StatusCode::NOT_FOUND,
            page(Some(&user), html! {
                h1 { class: style::H1, "Not found" }
                p {
                    class: style::MUTED,
                    "There is no such key. "
                    a { class: style::LINK, href: KEYS_PAGE, "Back to your SSH keys" }
                }
            }),
        )
            .into_response(),
        Err(err) => internal_error(err),
    }
}

fn keys_page_markup<'a>(
    headers: &HeaderMap,
    user: &'a User,
    keys: &'a [SshKey],
    form: &'a AddKeyForm,
    error: Option<&'a str>,
) -> impl IntoResponse + use<'a> {
    let example = CloneUrls::new(headers, &user.username, "repo").ssh;
    page(Some(user), html! {
        h1 { class: style::H1, "SSH keys" }
        p {
            class: style::MUTED,
            "Keys that may clone and push over SSH as "
            strong { class: "text-ink", {user.username.as_str()} }
            if let Some(example) = &example {
                ", for example "
                code { "git clone " {example.as_str()} }
            }
            "."
        }
        {key_list(keys)}
        h2 { class: style::H2, "Add a key" }
        {add_key_form(form, error)}
    })
}

fn key_list(keys: &[SshKey]) -> impl Render + '_ {
    html! {
        section {
            class: "flex flex-col gap-3",
            aria_label: "Your SSH keys",
            if keys.is_empty() {
                div {
                    class: style::EMPTY_CARD,
                    p { "You don't have any SSH keys yet." }
                }
            } else {
                ul {
                    class: style::REPO_LIST,
                    for key in keys.iter() {
                        li { {key_card(key)} }
                    }
                }
            }
        }
    }
}

fn key_card(key: &SshKey) -> impl Render + '_ {
    html! {
        div {
            class: style::KEY_CARD,
            div {
                class: "flex min-w-0 flex-col gap-1",
                h3 { class: style::REPO_CARD_TITLE, {key.name.as_str()} }
                code { class: "truncate text-xs text-ink-muted", {key.fingerprint.as_str()} }
                p {
                    class: "text-xs text-ink-muted",
                    "Added "
                    time {
                        datetime: {key.created_at.to_rfc3339()},
                        {key.created_at.format("%b %-d, %Y")}
                    }
                    if let Some(used) = key.last_used_at {
                        " · last used "
                        time { datetime: {used.to_rfc3339()}, {used.format("%b %-d, %Y")} }
                    } else {
                        " · never used"
                    }
                }
            }
            form {
                method: "post",
                action: {delete_url(key.id)},
                button { class: style::BUTTON_SMALL, r#type: "submit", "Delete" }
            }
        }
    }
}

fn add_key_form<'a>(form: &'a AddKeyForm, error: Option<&'a str>) -> impl Render + 'a {
    html! {
        form {
            class: style::FORM,
            method: "post",
            action: KEYS_PAGE,
            hx_post: KEYS_PAGE,
            hx_target: "this",
            hx_swap: "outerHTML",
            if let Some(error) = error {
                p { role: "alert", class: style::ERROR, {error} }
            }
            label {
                class: style::LABEL,
                r#for: "public_key",
                "Public key"
            }
            textarea {
                class: style::INPUT,
                id: "public_key",
                name: "public_key",
                rows: "4",
                placeholder: "ssh-ed25519 AAAA... you@example.com",
                spellcheck: "false",
                required: true,
                aria_describedby: "public_key-help",
                {form.public_key.as_str()}
            }
            small {
                id: "public_key-help",
                class: style::HELP,
                "The contents of a .pub file, for example ~/.ssh/id_ed25519.pub."
            }
            label {
                class: style::LABEL,
                r#for: "name",
                "Name (optional)"
            }
            input {
                class: style::INPUT,
                r#type: "text",
                id: "name",
                name: "name",
                value: {form.name.as_str()},
                maxlength: {ssh_keys::NAME_MAX},
                placeholder: "Defaults to the key's comment",
                autocomplete: "off",
            }
            button { class: style::BUTTON, r#type: "submit", "Add key" }
        }
    }
}

/// Back to the keys page: `303 See Other` for a plain form post, `HX-Redirect` for htmx.
fn redirect(headers: &HeaderMap) -> Response {
    if is_htmx(headers) {
        let mut response = StatusCode::OK.into_response();
        response
            .headers_mut()
            .insert("HX-Redirect", HeaderValue::from_static(KEYS_PAGE));
        response
    } else {
        Redirect::to(KEYS_PAGE).into_response()
    }
}

fn internal_error(err: impl std::fmt::Display) -> Response {
    tracing::error!("keys: {err}");
    (StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong").into_response()
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, header},
    };
    use tower::ServiceExt;

    use super::*;
    use crate::test_util::{TempDir, session_cookie, test_db, test_user};

    const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIKnMDC5DZxn0yitSCYVm0RSkfPHcLnpVoanNRJiNrJ7D ada@laptop";
    const FINGERPRINT: &str = "SHA256:tj6Mndb2KVc7QDtxf1F9j4U8B2kRWX1B6wrAIH5toZ4";

    async fn send(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, String) {
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, headers, String::from_utf8(body.to_vec()).unwrap())
    }

    fn get(uri: &str, cookie: &str) -> Request<Body> {
        Request::get(uri).header(header::COOKIE, cookie).body(Body::empty()).unwrap()
    }

    fn post(uri: &str, cookie: &str, body: String) -> Request<Body> {
        Request::post(uri)
            .header(header::COOKIE, cookie)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    }

    fn encode(value: &str) -> String {
        value
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect()
    }

    #[tokio::test]
    async fn add_list_and_delete_keys() {
        let db = test_db().await;
        let root = TempDir::new();
        let ada = test_user(&db, "ada").await;
        let bob = test_user(&db, "bob").await;
        let app = router().with_state(AppState { db: db.clone(), repos_root: root.path().into(), hook_secret: None });
        let ada_cookie = session_cookie(&db, &ada).await;
        let bob_cookie = session_cookie(&db, &bob).await;

        // Signed out: off to the login page.
        let (status, headers, _) = send(&app, Request::get(KEYS_PAGE).body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert_eq!(headers[header::LOCATION], "/login");

        let (status, _, html) = send(&app, get(KEYS_PAGE, &ada_cookie)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(html.contains("any SSH keys yet"));

        // Garbage is refused with the form and its error.
        let (status, _, html) = send(&app, post(KEYS_PAGE, &ada_cookie, "name=x&public_key=hello".into())).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(html.contains("role=\"alert\""));
        assert!(html.contains("not an SSH public key"));

        // A real key is added, named after its comment.
        let body = format!("name=&public_key={}", encode(KEY));
        let (status, headers, _) = send(&app, post(KEYS_PAGE, &ada_cookie, body.clone())).await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert_eq!(headers[header::LOCATION], KEYS_PAGE);
        let (_, _, html) = send(&app, get(KEYS_PAGE, &ada_cookie)).await;
        assert!(html.contains("ada@laptop"));
        assert!(html.contains(FINGERPRINT));
        assert!(html.contains("never used"));

        // Nobody can add it again, and bob does not see it.
        let (status, _, html) = send(&app, post(KEYS_PAGE, &bob_cookie, body)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(html.contains("already in use"));
        let (_, _, html) = send(&app, get(KEYS_PAGE, &bob_cookie)).await;
        assert!(!html.contains(FINGERPRINT));

        // Only ada can delete it.
        let id = ssh_keys::keys_of_user(&db, ada.id).await.unwrap()[0].id;
        let (status, _, _) = send(&app, post(&delete_url(id), &bob_cookie, String::new())).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(ssh_keys::keys_of_user(&db, ada.id).await.unwrap().len(), 1);
        let (status, _, _) = send(&app, post(&delete_url(id), &ada_cookie, String::new())).await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert!(ssh_keys::keys_of_user(&db, ada.id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn htmx_gets_the_bare_form_or_a_redirect() {
        let db = test_db().await;
        let root = TempDir::new();
        let ada = test_user(&db, "ada").await;
        let app = router().with_state(AppState { db: db.clone(), repos_root: root.path().into(), hook_secret: None });
        let cookie = session_cookie(&db, &ada).await;

        let mut request = post(KEYS_PAGE, &cookie, "public_key=nope".into());
        request.headers_mut().insert("HX-Request", HeaderValue::from_static("true"));
        let (status, _, html) = send(&app, request).await;
        assert_eq!(status, StatusCode::OK);
        assert!(html.starts_with("<form"), "{html}");
        assert!(html.contains("not an SSH public key"));

        let mut request = post(KEYS_PAGE, &cookie, format!("public_key={}", encode(KEY)));
        request.headers_mut().insert("HX-Request", HeaderValue::from_static("true"));
        let (status, headers, _) = send(&app, request).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["HX-Redirect"], KEYS_PAGE);
    }
}

//! `/settings/tokens`: the signed-in user's personal access tokens, which git
//! takes instead of the password (HTTP Basic auth, see `crate::git_http`).
//!
//! `GET` lists them, `POST` creates one and shows it once (only its SHA-256 is
//! stored), and `POST /settings/tokens/{id}/delete` deletes one. Like the
//! other forms these are plain `POST` forms that also carry `hx-post`: with
//! htmx the `#tokens` section is swapped in place.

use axum::{
    Form, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use chrono::Utc;
use rand::{Rng, distributions::Alphanumeric, rngs::OsRng};
use rip_templating::{Render, html};
use serde::Deserialize;

use super::{
    CurrentUser,
    auth::{hash_token, internal_error, is_htmx},
    layout::page,
    style,
};
use crate::{
    AppState,
    db::{self, models::{AccessToken, User}},
};

pub const TOKENS_PAGE: &str = "/settings/tokens";
const DELETE_ROUTE: &str = "/settings/tokens/{id}/delete";

/// Every token starts with this, so a leaked one is easy to recognize (and to
/// tell from a password).
pub const TOKEN_PREFIX: &str = "rip_";
/// Random characters after [`TOKEN_PREFIX`].
const TOKEN_RANDOM_LEN: usize = 40;
const NAME_MAX: usize = 100;

/// A token row: name and dates on the left, the delete button on the right.
const TOKEN_ROW: &str = "flex items-center justify-between gap-4 rounded-card border border-line \
    bg-surface p-4 shadow-card";
/// The new token, shown once.
const NEW_TOKEN: &str = "flex flex-col gap-2 rounded-card border border-accent/40 bg-brand-50 p-4 \
    text-sm text-ink dark:bg-accent/10";
const CODE: &str = "block break-all rounded-control border border-line bg-surface px-3 py-2 \
    font-mono text-sm text-ink select-all";
const DELETE_BUTTON: &str = "rounded-control border border-danger/40 px-3 py-1.5 text-sm \
    font-medium text-danger hover:bg-danger/10 \
    focus:outline-none focus-visible:ring-2 focus-visible:ring-danger/30";

pub fn router() -> Router<AppState> {
    Router::new()
        .route(TOKENS_PAGE, get(tokens_page).post(create))
        .route(DELETE_ROUTE, post(delete))
}

/// A fresh token: [`TOKEN_PREFIX`] and 40 random letters and digits.
pub fn generate_token() -> String {
    let random: String = OsRng
        .sample_iter(&Alphanumeric)
        .take(TOKEN_RANDOM_LEN)
        .map(char::from)
        .collect();
    format!("{TOKEN_PREFIX}{random}")
}

/// Whether `secret` has the shape of a token from [`generate_token`].
pub fn looks_like_token(secret: &str) -> bool {
    secret.strip_prefix(TOKEN_PREFIX).is_some_and(|random| {
        random.len() == TOKEN_RANDOM_LEN && random.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CreateTokenForm {
    name: String,
}

/// What the `#tokens` section shows besides the list.
#[derive(Clone, Copy, Default)]
struct Notice<'a> {
    /// The token just created, shown this once.
    created: Option<&'a str>,
    error: Option<&'a str>,
    /// The name the user typed, kept after an error.
    name: &'a str,
}

async fn tokens_page(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
) -> Result<Response, Response> {
    let tokens = db::tokens::tokens_of(&state.db, user.id)
        .await
        .map_err(internal_error)?;
    Ok(tokens_page_markup(&user, &tokens, Notice::default()).into_response())
}

async fn create(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    headers: HeaderMap,
    Form(form): Form<CreateTokenForm>,
) -> Result<Response, Response> {
    let name = form.name.trim();
    let error = if name.is_empty() {
        Some("Give the token a name, such as the machine it is for.")
    } else if name.chars().count() > NAME_MAX {
        Some("Token names can be at most 100 characters long.")
    } else {
        None
    };

    let token = match error {
        Some(_) => None,
        None => {
            let token = generate_token();
            db::tokens::create_token(&state.db, user.id, name, &hash_token(&token), Utc::now())
                .await
                .map_err(internal_error)?;
            Some(token)
        }
    };
    let tokens = db::tokens::tokens_of(&state.db, user.id)
        .await
        .map_err(internal_error)?;
    let notice = Notice {
        created: token.as_deref(),
        error,
        name: if error.is_some() { name } else { "" },
    };

    Ok(if is_htmx(&headers) {
        // htmx only swaps 2xx responses, so an error comes back with a 200 too.
        Html(tokens_section(&tokens, notice).render()).into_response()
    } else if error.is_some() {
        (StatusCode::UNPROCESSABLE_ENTITY, tokens_page_markup(&user, &tokens, notice)).into_response()
    } else {
        tokens_page_markup(&user, &tokens, notice).into_response()
    })
}

async fn delete(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Response, Response> {
    // Someone else's token and a missing one look the same.
    if !db::tokens::delete_token(&state.db, user.id, id)
        .await
        .map_err(internal_error)?
    {
        return Ok((StatusCode::NOT_FOUND, "No such token").into_response());
    }
    if is_htmx(&headers) {
        let tokens = db::tokens::tokens_of(&state.db, user.id)
            .await
            .map_err(internal_error)?;
        Ok(Html(tokens_section(&tokens, Notice::default()).render()).into_response())
    } else {
        Ok(Redirect::to(TOKENS_PAGE).into_response())
    }
}

fn tokens_page_markup<'a>(
    user: &'a User,
    tokens: &'a [AccessToken],
    notice: Notice<'a>,
) -> impl IntoResponse + 'a {
    page(Some(user), html! {
        h1 { class: style::H1, "Access tokens" }
        p {
            class: style::MUTED,
            "Git can sign in with a token instead of your password: when it asks, give your \
             username and the token as the password. Delete a token to stop it working."
        }
        {tokens_section(tokens, notice)}
    })
}

/// The part of the page htmx swaps: the new token, the form, and the list.
fn tokens_section<'a>(tokens: &'a [AccessToken], notice: Notice<'a>) -> impl Render + 'a {
    html! {
        section {
            id: "tokens",
            class: "flex flex-col gap-6",
            if let Some(token) = notice.created {
                div {
                    class: NEW_TOKEN,
                    role: "status",
                    p { strong { "Copy your new token now." } " It is not shown again." }
                    code { class: CODE, {token} }
                }
            }
            form {
                class: style::FORM,
                method: "post",
                action: TOKENS_PAGE,
                hx_post: TOKENS_PAGE,
                hx_target: "#tokens",
                hx_swap: "outerHTML",
                if let Some(error) = notice.error {
                    p { role: "alert", class: style::ERROR, {error} }
                }
                label { class: style::LABEL, r#for: "name", "Token name" }
                input {
                    class: style::INPUT,
                    r#type: "text",
                    id: "name",
                    name: "name",
                    value: {notice.name},
                    maxlength: {NAME_MAX},
                    placeholder: "laptop",
                    autocomplete: "off",
                    required: true,
                }
                button { class: style::BUTTON, r#type: "submit", "Create token" }
            }
            div {
                class: "flex flex-col gap-3",
                h2 {
                    class: style::H2,
                    "Your tokens "
                    span { class: style::COUNT, {tokens.len()} }
                }
                if tokens.is_empty() {
                    p { class: style::EMPTY_CARD, "You don't have any tokens yet." }
                } else {
                    ul {
                        class: "flex flex-col gap-3",
                        for token in tokens.iter() {
                            li { {token_row(token)} }
                        }
                    }
                }
            }
        }
    }
}

fn token_row(token: &AccessToken) -> impl Render + '_ {
    let delete = format!("{TOKENS_PAGE}/{}/delete", token.id);
    html! {
        div {
            class: TOKEN_ROW,
            div {
                class: "flex min-w-0 flex-col gap-1",
                strong { class: "truncate text-ink", {token.name.as_str()} }
                p {
                    class: "text-xs text-ink-muted",
                    "Created "
                    time {
                        datetime: {token.created_at.to_rfc3339()},
                        {token.created_at.format("%b %-d, %Y")}
                    }
                    " · "
                    if let Some(used) = token.last_used_at {
                        "Last used "
                        time { datetime: {used.to_rfc3339()}, {used.format("%b %-d, %Y")} }
                    } else {
                        "Never used"
                    }
                }
            }
            form {
                method: "post",
                action: {delete.clone()},
                hx_post: {delete},
                hx_target: "#tokens",
                hx_swap: "outerHTML",
                hx_confirm: "Delete this token? Git clients using it stop working.",
                button { class: DELETE_BUTTON, r#type: "submit", "Delete" }
            }
        }
    }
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

    #[test]
    fn tokens_have_the_prefix_and_differ() {
        let a = generate_token();
        assert!(looks_like_token(&a), "{a}");
        assert_eq!(a.len(), TOKEN_PREFIX.len() + TOKEN_RANDOM_LEN);
        assert_ne!(a, generate_token());
        assert!(!looks_like_token("rip_short"));
        assert!(!looks_like_token("hunter2"));
    }

    async fn send(app: &Router, request: Request<Body>) -> (StatusCode, String) {
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    fn post(uri: &str, cookie: &str, body: &str) -> Request<Body> {
        Request::post(uri)
            .header(header::COOKIE, cookie)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn create_shows_the_token_once_and_only_the_owner_can_delete_it() {
        let db = test_db().await;
        let root = TempDir::new();
        let ada = test_user(&db, "ada").await;
        let bob = test_user(&db, "bob").await;
        let app = router().with_state(AppState {
            db: db.clone(),
            repos_root: root.path().into(),
            hook_secret: None,
        });
        let ada_cookie = session_cookie(&db, &ada).await;
        let bob_cookie = session_cookie(&db, &bob).await;

        // Signed out: off to the login page.
        let request = Request::get(TOKENS_PAGE).body(Body::empty()).unwrap();
        let (status, _) = send(&app, request).await;
        assert_eq!(status, StatusCode::SEE_OTHER);

        let (status, html) = send(&app, post(TOKENS_PAGE, &ada_cookie, "name=")).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(html.contains("Give the token a name"));

        let (status, html) = send(&app, post(TOKENS_PAGE, &ada_cookie, "name=laptop")).await;
        assert_eq!(status, StatusCode::OK);
        let stored = db::tokens::tokens_of(&db, ada.id).await.unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].name, "laptop");
        let marker = "select-all\">";
        let start = html.find(marker).expect("the new token is shown") + marker.len();
        let token = &html[start..start + TOKEN_PREFIX.len() + TOKEN_RANDOM_LEN];
        assert!(looks_like_token(token));
        assert_eq!(stored[0].token_hash, hash_token(token));

        // The list shows the name but never the token again.
        let request = Request::get(TOKENS_PAGE)
            .header(header::COOKIE, &ada_cookie)
            .body(Body::empty())
            .unwrap();
        let (status, html) = send(&app, request).await;
        assert_eq!(status, StatusCode::OK);
        assert!(html.contains("laptop"));
        assert!(!html.contains(token));

        let delete = format!("{TOKENS_PAGE}/{}/delete", stored[0].id);
        let (status, _) = send(&app, post(&delete, &bob_cookie, "")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(db::tokens::tokens_of(&db, ada.id).await.unwrap().len(), 1);

        let (status, _) = send(&app, post(&delete, &ada_cookie, "")).await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert!(db::tokens::tokens_of(&db, ada.id).await.unwrap().is_empty());
    }
}

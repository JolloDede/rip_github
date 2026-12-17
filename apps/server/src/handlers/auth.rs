//! Registration, login and logout with a username (or e-mail) and password.
//!
//! A successful login stores a random token in the `rip_session` cookie and the
//! token's SHA-256 in the `session` table. Handlers get the logged-in user with
//! the [`CurrentUser`] extractor (or `Option<CurrentUser>` when logging in is
//! optional).
//!
//! The forms are plain `POST` forms, so they work without JavaScript. They also
//! carry `hx-post`: once htmx is loaded on the page, a failed submit swaps in
//! just the form with its error, and a successful one redirects via `HX-Redirect`.

use std::sync::LazyLock;

use argon2::{
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString,
};
use axum::{
    Form, Router,
    extract::{FromRequestParts, OptionalFromRequestParts, State},
    http::{HeaderMap, HeaderValue, StatusCode, request::Parts},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use chrono::{Duration, Utc};
use rand::{RngCore, rngs::OsRng};
use rip_templating::{Render, html};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{layout::html_layout, style};
use crate::{
    AppState,
    db::{self, auth::CreateUserError, models::User},
};

pub const SESSION_COOKIE: &str = "rip_session";
const SESSION_DAYS: i64 = 30;

/// Where users land after logging in or registering, and after logging out.
const HOME: &str = "/";
const LOGIN: &str = "/login";
const REGISTER: &str = "/register";
const LOGOUT: &str = "/logout";

const USERNAME_MAX: usize = 39;
const PASSWORD_MIN: usize = 8;
// Argon2 hashes any length, but there is no reason to accept megabytes.
const PASSWORD_MAX: usize = 1024;

/// Names that would clash with top-level routes if user pages move to `/{username}`.
const RESERVED_USERNAMES: &[&str] = &[
    "admin", "api", "assets", "login", "logout", "new", "register", "settings", "static", "test",
];

pub fn router() -> Router<AppState> {
    Router::new()
        .route(LOGIN, get(login_page).post(login))
        .route(REGISTER, get(register_page).post(register))
        .route(LOGOUT, post(logout))
}

// ---------------------------------------------------------------------------
// Current user
// ---------------------------------------------------------------------------

/// The logged-in user. As an extractor it redirects to the login page when
/// nobody is logged in; use `Option<CurrentUser>` to allow anonymous visitors.
pub struct CurrentUser(pub User);

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        match <Self as OptionalFromRequestParts<AppState>>::from_request_parts(parts, state).await? {
            Some(user) => Ok(user),
            None => Err(Redirect::to(LOGIN).into_response()),
        }
    }
}

impl OptionalFromRequestParts<AppState> for CurrentUser {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Option<Self>, Response> {
        let jar = CookieJar::from_headers(&parts.headers);
        let Some(cookie) = jar.get(SESSION_COOKIE) else {
            return Ok(None);
        };
        let user = db::auth::user_for_session(&state.db, &hash_token(cookie.value()), Utc::now())
            .await
            .map_err(internal_error)?;
        Ok(user.map(CurrentUser))
    }
}

// ---------------------------------------------------------------------------
// Login
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct LoginForm {
    /// A username or an e-mail address.
    login: String,
    password: String,
}

async fn login_page(user: Option<CurrentUser>) -> Response {
    if user.is_some() {
        return Redirect::to(HOME).into_response();
    }
    login_page_markup(&LoginForm::default(), None).into_response()
}

async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
    Form(form): Form<LoginForm>,
) -> Result<Response, Response> {
    let login = form.login.trim();
    let user = db::auth::user_by_login(&state.db, login)
        .await
        .map_err(internal_error)?;

    // Users without a password (OAuth-only) and unknown users take the same
    // path, and still pay for one hash check, so the response does not tell
    // an attacker which usernames exist.
    let stored_hash = user
        .as_ref()
        .and_then(|user| user.password_hash.clone())
        .unwrap_or_else(|| DUMMY_HASH.clone());
    let password_ok = verify_password(form.password.clone(), stored_hash).await?;

    match user {
        Some(user) if password_ok && user.password_hash.is_some() => {
            let jar = start_session(&state, jar, &user).await?;
            Ok((jar, redirect(&headers, HOME)).into_response())
        }
        _ => Ok(form_error(
            &headers,
            login_form(&form, Some("Wrong username or password.")),
            login_page_markup(&form, Some("Wrong username or password.")),
        )),
    }
}

fn login_page_markup<'a>(form: &'a LoginForm, error: Option<&'a str>) -> impl IntoResponse + 'a {
    html! {
        html_layout {
            h1 { class: style::H1, "Sign in" }
            {login_form(form, error)}
            p {
                class: style::MUTED,
                "New here? "
                a { class: style::LINK, href: "/register", "Create an account" }
            }
        }
    }
}

fn login_form<'a>(form: &'a LoginForm, error: Option<&'a str>) -> impl Render + 'a {
    html! {
        form {
            class: style::FORM,
            method: "post",
            action: "/login",
            hx_post: "/login",
            hx_target: "this",
            hx_swap: "outerHTML",
            {form_error_message(error)}
            label {
                class: style::LABEL,
                r#for: "login",
                "Username or e-mail"
            }
            input {
                class: style::INPUT,
                r#type: "text",
                id: "login",
                name: "login",
                value: {form.login.as_str()},
                autocomplete: "username",
                autofocus: true,
                required: true,
            }
            label {
                class: style::LABEL,
                r#for: "password",
                "Password"
            }
            input {
                class: style::INPUT,
                r#type: "password",
                id: "password",
                name: "password",
                autocomplete: "current-password",
                required: true,
            }
            button { class: style::BUTTON, r#type: "submit", "Sign in" }
        }
    }
}

// ---------------------------------------------------------------------------
// Registration
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RegisterForm {
    username: String,
    e_mail: String,
    password: String,
    password_confirm: String,
}

async fn register_page(user: Option<CurrentUser>) -> Response {
    if user.is_some() {
        return Redirect::to(HOME).into_response();
    }
    register_page_markup(&RegisterForm::default(), None).into_response()
}

async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
    Form(mut form): Form<RegisterForm>,
) -> Result<Response, Response> {
    form.username = form.username.trim().to_string();
    form.e_mail = form.e_mail.trim().to_string();

    let error = match validate_registration(&form) {
        Err(message) => Some(message.to_string()),
        Ok(()) => {
            let hash = hash_password(form.password.clone()).await?;
            match db::auth::create_password_user(
                &state.db,
                &form.username,
                &form.e_mail,
                &hash,
                Utc::now(),
            )
            .await
            {
                Ok(user) => {
                    let jar = start_session(&state, jar, &user).await?;
                    return Ok((jar, redirect(&headers, HOME)).into_response());
                }
                Err(CreateUserError::UsernameTaken) => {
                    Some("That username is already taken.".to_string())
                }
                Err(CreateUserError::EmailTaken) => {
                    Some("An account with that e-mail address already exists.".to_string())
                }
                Err(CreateUserError::Db(err)) => return Err(internal_error(err)),
            }
        }
    };

    Ok(form_error(
        &headers,
        register_form(&form, error.as_deref()),
        register_page_markup(&form, error.as_deref()),
    ))
}

fn validate_registration(form: &RegisterForm) -> Result<(), &'static str> {
    let username = form.username.as_str();
    if username.is_empty() {
        return Err("Pick a username.");
    }
    if username.len() > USERNAME_MAX {
        return Err("Usernames can be at most 39 characters long.");
    }
    if !username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("Usernames can only contain letters, digits, '-' and '_'.");
    }
    if username.starts_with('-') || username.starts_with('_') {
        return Err("Usernames have to start with a letter or a digit.");
    }
    if RESERVED_USERNAMES
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(username))
    {
        return Err("That username is reserved.");
    }

    let e_mail = form.e_mail.as_str();
    match e_mail.split_once('@') {
        Some((local, domain))
            if !local.is_empty()
                && !domain.is_empty()
                && !domain.contains('@')
                && e_mail.len() <= 254
                && !e_mail.chars().any(char::is_whitespace) => {}
        _ => return Err("Enter a valid e-mail address."),
    }

    let password_len = form.password.chars().count();
    if password_len < PASSWORD_MIN {
        return Err("Passwords need at least 8 characters.");
    }
    if password_len > PASSWORD_MAX {
        return Err("Passwords can be at most 1024 characters long.");
    }
    if form.password != form.password_confirm {
        return Err("The passwords do not match.");
    }

    Ok(())
}

fn register_page_markup<'a>(
    form: &'a RegisterForm,
    error: Option<&'a str>,
) -> impl IntoResponse + 'a {
    html! {
        html_layout {
            h1 { class: style::H1, "Create an account" }
            {register_form(form, error)}
            p {
                class: style::MUTED,
                "Already have an account? "
                a { class: style::LINK, href: "/login", "Sign in" }
            }
        }
    }
}

fn register_form<'a>(form: &'a RegisterForm, error: Option<&'a str>) -> impl Render + 'a {
    html! {
        form {
            class: style::FORM,
            method: "post",
            action: "/register",
            hx_post: "/register",
            hx_target: "this",
            hx_swap: "outerHTML",
            {form_error_message(error)}
            label {
                class: style::LABEL,
                r#for: "username",
                "Username"
            }
            input {
                class: style::INPUT,
                r#type: "text",
                id: "username",
                name: "username",
                value: {form.username.as_str()},
                autocomplete: "username",
                maxlength: "39",
                autofocus: true,
                required: true,
            }
            label {
                class: style::LABEL,
                r#for: "e_mail",
                "E-mail"
            }
            input {
                class: style::INPUT,
                r#type: "email",
                id: "e_mail",
                name: "e_mail",
                value: {form.e_mail.as_str()},
                autocomplete: "email",
                required: true,
            }
            label {
                class: style::LABEL,
                r#for: "password",
                "Password"
            }
            input {
                class: style::INPUT,
                r#type: "password",
                id: "password",
                name: "password",
                autocomplete: "new-password",
                minlength: "8",
                required: true,
            }
            label {
                class: style::LABEL,
                r#for: "password_confirm",
                "Repeat password"
            }
            input {
                class: style::INPUT,
                r#type: "password",
                id: "password_confirm",
                name: "password_confirm",
                autocomplete: "new-password",
                minlength: "8",
                required: true,
            }
            button { class: style::BUTTON, r#type: "submit", "Create account" }
        }
    }
}

// ---------------------------------------------------------------------------
// Logout
// ---------------------------------------------------------------------------

async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
) -> Result<Response, Response> {
    if let Some(cookie) = jar.get(SESSION_COOKIE) {
        db::auth::delete_session(&state.db, &hash_token(cookie.value()))
            .await
            .map_err(internal_error)?;
    }
    let jar = jar.remove(Cookie::build(SESSION_COOKIE).path("/"));
    Ok((jar, redirect(&headers, LOGIN)).into_response())
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn form_error_message(error: Option<&str>) -> impl Render + '_ {
    html! {
        if let Some(error) = error {
            p { role: "alert", class: style::ERROR, {error} }
        }
    }
}

/// Answers a form that failed validation. htmx only swaps 2xx responses, so an
/// htmx request gets the bare form with a 200; a plain form post gets the whole
/// page with a 422.
fn form_error(headers: &HeaderMap, fragment: impl Render, page: impl IntoResponse) -> Response {
    if is_htmx(headers) {
        Html(fragment.render()).into_response()
    } else {
        (StatusCode::UNPROCESSABLE_ENTITY, page).into_response()
    }
}

/// A `303 See Other` for a plain form post. htmx would follow that redirect
/// and swap the next page into the form, so it gets `HX-Redirect` instead.
fn redirect(headers: &HeaderMap, to: &'static str) -> Response {
    if is_htmx(headers) {
        let mut response = StatusCode::OK.into_response();
        response
            .headers_mut()
            .insert("HX-Redirect", HeaderValue::from_static(to));
        response
    } else {
        Redirect::to(to).into_response()
    }
}

pub(super) fn is_htmx(headers: &HeaderMap) -> bool {
    headers.get("HX-Request").is_some_and(|value| value == "true")
}

async fn start_session(state: &AppState, jar: CookieJar, user: &User) -> Result<CookieJar, Response> {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let token = hex::encode(bytes);

    let now = Utc::now();
    db::auth::create_session(
        &state.db,
        &hash_token(&token),
        user.id,
        now,
        now + Duration::days(SESSION_DAYS),
    )
    .await
    .map_err(internal_error)?;
    db::auth::record_login(&state.db, user.id, now)
        .await
        .map_err(internal_error)?;

    // TODO: add `.secure(true)` once the server runs behind HTTPS.
    let cookie = Cookie::build((SESSION_COOKIE, token))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .max_age(time::Duration::days(SESSION_DAYS));
    Ok(jar.add(cookie))
}

fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Argon2 is slow on purpose, so it runs on the blocking thread pool.
async fn hash_password(password: String) -> Result<String, Response> {
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|hash| hash.to_string())
    })
    .await
    .map_err(internal_error)?
    .map_err(internal_error)
}

async fn verify_password(password: String, hash: String) -> Result<bool, Response> {
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash)
            .and_then(|hash| Argon2::default().verify_password(password.as_bytes(), &hash))
            .is_ok()
    })
    .await
    .map_err(internal_error)
}

/// Checked against when a login names no user, so that case takes as long as a wrong password.
static DUMMY_HASH: LazyLock<String> = LazyLock::new(|| {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(b"not a real password", &salt)
        .expect("hashing a constant cannot fail")
        .to_string()
});

fn internal_error(err: impl std::fmt::Display) -> Response {
    tracing::error!("auth: {err}");
    (StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong").into_response()
}

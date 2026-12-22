//! Git's smart HTTP protocol: `git clone http://host/{owner}/{name}.git` and
//! `git push` to the same URL.
//!
//! Three routes, all under the repository's URL:
//!
//! - `GET  /{owner}/{repo}/info/refs?service=git-upload-pack|git-receive-pack`
//! - `POST /{owner}/{repo}/git-upload-pack` (fetch, clone)
//! - `POST /{owner}/{repo}/git-receive-pack` (push)
//!
//! `{repo}` is normally `name.git`; [`access::find_repo`] strips the suffix.
//! The dumb protocol (plain files such as `HEAD` or `objects/...`, and
//! `info/refs` without a service) is refused.
//!
//! Every request first goes through HTTP Basic auth ([`authenticate`]) and
//! [`access::authorize`]; only then does [`cgi::run`] hand it to
//! `git http-backend`, pointed at the `path` of the repository row that
//! `authorize` returned. How the answer of `authorize` becomes a status:
//!
//! | credentials | `Allow`       | `Deny` | `NotFound` |
//! |-------------|---------------|--------|------------|
//! | none        | git's answer  | 401    | 401        |
//! | valid       | git's answer  | 403    | 404        |
//! | wrong       | 401           | 401    | 401        |
//!
//! A 401 carries `WWW-Authenticate: Basic`, so git asks for credentials (or
//! uses the ones in the URL) and tries again. An anonymous request for a
//! private repository gets the same 401 as one for a missing repository, so
//! it learns nothing about whether it exists.

use axum::{
    Router,
    extract::{DefaultBodyLimit, Path, RawQuery, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::Utc;

use crate::{
    AppState,
    access::{self, Access, Action},
    db::{self, models::User},
    handlers::{hash_token, looks_like_token},
    password,
};

mod cgi;
#[cfg(test)]
mod tests;

/// The realm in `WWW-Authenticate`, which git shows when it asks for a password.
const REALM: &str = "Basic realm=\"rip_git\"";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/{owner}/{repo}/info/refs", get(info_refs))
        .route("/{owner}/{repo}/git-upload-pack", post(upload_pack))
        .route("/{owner}/{repo}/git-receive-pack", post(receive_pack))
        // A push can be as big as the repository; the body is streamed to
        // git, never held in memory.
        .layer(DefaultBodyLimit::disable())
}

/// The two git programs that speak the smart protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Service {
    UploadPack,
    ReceivePack,
}

impl Service {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "git-upload-pack" => Some(Self::UploadPack),
            "git-receive-pack" => Some(Self::ReceivePack),
            _ => None,
        }
    }

    fn action(self) -> Action {
        match self {
            Self::UploadPack => Action::Read,
            Self::ReceivePack => Action::Write,
        }
    }

    /// The path below the repository that `git http-backend` expects for a POST.
    fn rpc_path(self) -> &'static str {
        match self {
            Self::UploadPack => "/git-upload-pack",
            Self::ReceivePack => "/git-receive-pack",
        }
    }
}

async fn info_refs(
    State(state): State<AppState>,
    Path((owner, repo)): Path<(String, String)>,
    RawQuery(query): RawQuery,
    request: Request,
) -> Response {
    let query = query.unwrap_or_default();
    let service = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("service="))
        .and_then(Service::from_name);
    let Some(service) = service else {
        return text(
            StatusCode::FORBIDDEN,
            "Only git's smart HTTP protocol is supported; please upgrade git.",
        );
    };
    serve(&state, &owner, &repo, service, "/info/refs", query, request).await
}

async fn upload_pack(
    State(state): State<AppState>,
    Path((owner, repo)): Path<(String, String)>,
    RawQuery(query): RawQuery,
    request: Request,
) -> Response {
    let service = Service::UploadPack;
    let query = query.unwrap_or_default();
    serve(&state, &owner, &repo, service, service.rpc_path(), query, request).await
}

async fn receive_pack(
    State(state): State<AppState>,
    Path((owner, repo)): Path<(String, String)>,
    RawQuery(query): RawQuery,
    request: Request,
) -> Response {
    let service = Service::ReceivePack;
    let query = query.unwrap_or_default();
    serve(&state, &owner, &repo, service, service.rpc_path(), query, request).await
}

/// Authenticates, authorizes, and on success runs `git http-backend`.
async fn serve(
    state: &AppState,
    owner: &str,
    repo: &str,
    service: Service,
    path_suffix: &'static str,
    query: String,
    request: Request,
) -> Response {
    let user = match authenticate(&state.db, request.headers()).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    let action = service.action();
    let (access, repo) = match access::authorize(&state.db, user.as_ref(), owner, repo, action).await
    {
        Ok(answer) => answer,
        Err(err) => return internal_error(err),
    };

    match (access, repo, &user) {
        (Access::Allow, Some(repo), _) => {
            let (parts, body) = request.into_parts();
            let cgi = cgi::CgiRequest {
                repo_path: &repo.path,
                path_suffix,
                method: parts.method.as_str(),
                query: &query,
                headers: &parts.headers,
                remote_user: user.as_ref().map(|user| user.username.as_str()),
                receive_pack: action == Action::Write,
            };
            cgi::run(cgi, body).await
        }
        (_, _, None) => unauthorized("Authentication required"),
        (Access::Deny, _, Some(_)) => text(
            StatusCode::FORBIDDEN,
            "You do not have permission to push to this repository.",
        ),
        // `NotFound`, and `Allow` without a repository, which `authorize` never answers.
        (_, _, Some(_)) => text(StatusCode::NOT_FOUND, "Repository not found"),
    }
}

/// The user an `Authorization: Basic` header names, `None` without one.
///
/// The username part is a username or an e-mail address; the password part
/// is the account password or one of the user's access tokens (see
/// `handlers::tokens`). Any header that does not check out is a 401, never
/// an anonymous request.
async fn authenticate(db: &db::Db, headers: &HeaderMap) -> Result<Option<User>, Response> {
    let Some(value) = headers.get(header::AUTHORIZATION) else {
        return Ok(None);
    };
    let wrong = || unauthorized("Wrong username, password or token");
    let Some((login, secret)) = parse_basic(value) else {
        return Err(wrong());
    };

    if looks_like_token(&secret) {
        let user = db::tokens::user_for_token(db, &hash_token(&secret), Utc::now())
            .await
            .map_err(internal_error)?;
        if let Some(user) = user {
            // A token only works together with the name of its owner.
            if user.username.eq_ignore_ascii_case(&login) || user.e_mail.eq_ignore_ascii_case(&login) {
                return Ok(Some(user));
            }
            return Err(wrong());
        }
        // Not a token after all; maybe a password that looks like one.
    }

    match password::check_login(db, &login, &secret).await {
        Ok(Some(user)) => Ok(Some(user)),
        Ok(None) => Err(wrong()),
        Err(err) => Err(internal_error(err)),
    }
}

/// `(login, secret)` from `Basic base64(login:secret)`.
fn parse_basic(value: &HeaderValue) -> Option<(String, String)> {
    let value = value.to_str().ok()?;
    let (scheme, encoded) = value.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = String::from_utf8(STANDARD.decode(encoded.trim()).ok()?).ok()?;
    let (login, secret) = decoded.split_once(':')?;
    let login = login.trim();
    if login.is_empty() {
        return None;
    }
    Some((login.to_string(), secret.to_string()))
}

fn unauthorized(message: &'static str) -> Response {
    let mut response = text(StatusCode::UNAUTHORIZED, message);
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static(REALM));
    response
}

fn text(status: StatusCode, message: &'static str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        format!("{message}\n"),
    )
        .into_response()
}

fn internal_error(err: impl std::fmt::Display) -> Response {
    tracing::error!("git http: {err}");
    text(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong")
}

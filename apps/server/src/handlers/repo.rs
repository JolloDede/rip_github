//! Creating a repository from the browser, the repository page it leads to,
//! and the profile page that lists a user's repositories as cards.
//!
//! `GET /new` shows the form, `POST /new` takes it as a urlencoded
//! [`CreateRepoRequest`] and hands it to [`crate::repos::create_repo`], the same
//! function the JSON API calls. Like the forms in `auth.rs` it is a plain `POST`
//! form that also carries `hx-post`: a refused submit swaps in just the form with
//! its errors, a successful one redirects via `HX-Redirect`.

use axum::{
    Form, Router,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use rip_api::{
    CreateRepoError, CreateRepoRequest, NEW_REPO_PAGE, REPO_DESCRIPTION_MAX, REPO_NAME_MAX,
    REPO_PAGE_ROUTE, USER_PAGE_ROUTE, Visibility, repo_page,
};
use rip_templating::{Render, html};

use super::{CurrentUser, auth::is_htmx, layout::page, style};
use crate::{
    AppState, db,
    db::models::{Repo, User},
    repos::{self, CreateRepoFailure},
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(NEW_REPO_PAGE, get(new_repo_page).post(new_repo))
        .route(USER_PAGE_ROUTE, get(profile_page))
        .route(REPO_PAGE_ROUTE, get(repo_page_view))
}

// ---------------------------------------------------------------------------
// New repository
// ---------------------------------------------------------------------------

async fn new_repo_page(CurrentUser(user): CurrentUser) -> Response {
    new_repo_page_markup(&user, CreateRepoRequest::default(), None).into_response()
}

async fn new_repo(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    headers: HeaderMap,
    Form(form): Form<CreateRepoRequest>,
) -> Result<Response, Response> {
    // `create_repo` normalizes too; doing it here as well means a refused form
    // comes back with the trimmed values the server actually checked.
    let form = form.normalized();

    let error = match repos::create_repo(&state.db, &state.repos_root, &user, form.clone()).await {
        Ok(repo) => return Ok(redirect(&headers, &repo_page(&user.username, &repo.name))),
        Err(CreateRepoFailure::Rejected(error)) => error,
        Err(CreateRepoFailure::Internal(err)) => return Err(internal_error(err)),
    };

    let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY);
    if is_htmx(&headers) {
        // htmx only swaps 2xx responses, so the bare form goes back with a 200.
        Ok(Html(new_repo_form(&user.username, &form, Some(error)).render()).into_response())
    } else {
        Ok((status, new_repo_page_markup(&user, form, Some(error))).into_response())
    }
}

fn new_repo_page_markup(
    user: &User,
    form: CreateRepoRequest,
    error: Option<CreateRepoError>,
) -> impl IntoResponse + '_ {
    page(Some(user), html! {
        h1 { class: style::H1, "Create a new repository" }
        {new_repo_form(&user.username, &form, error)}
        p { class: style::MUTED, a { class: style::LINK, href: "/", "Cancel" } }
    })
}

fn new_repo_form<'a>(
    owner: &'a str,
    form: &'a CreateRepoRequest,
    error: Option<CreateRepoError>,
) -> impl Render + 'a {
    let name_error = error.filter(|e| e.field() == "name");
    let description_error = error.filter(|e| e.field() == "description");
    html! {
        form {
            class: style::FORM,
            method: "post",
            action: NEW_REPO_PAGE,
            hx_post: NEW_REPO_PAGE,
            hx_target: "this",
            hx_swap: "outerHTML",
            p {
                class: style::MUTED,
                "Owner: "
                strong { class: "text-ink", {owner} }
            }
            label {
                class: style::LABEL,
                r#for: "name",
                "Repository name"
            }
            input {
                class: style::INPUT,
                r#type: "text",
                id: "name",
                name: "name",
                value: {form.name.as_str()},
                maxlength: {REPO_NAME_MAX},
                pattern: "[A-Za-z0-9._\\-]+",
                autocomplete: "off",
                autofocus: true,
                required: true,
                aria_invalid: {aria_invalid(name_error)},
                aria_describedby: "name-help",
            }
            small {
                id: "name-help",
                class: style::HELP,
                "Letters, digits, '-', '_' and '.'; may not start with '.' or end with '.git'."
            }
            {field_error("name-error", name_error)}
            label {
                class: style::LABEL,
                r#for: "description",
                "Description (optional)"
            }
            input {
                class: style::INPUT,
                r#type: "text",
                id: "description",
                name: "description",
                value: {form.description.as_str()},
                maxlength: {REPO_DESCRIPTION_MAX},
                aria_invalid: {aria_invalid(description_error)},
            }
            {field_error("description-error", description_error)}
            fieldset {
                class: style::FIELDSET,
                legend { class: style::LEGEND, "Visibility" }
                for visibility in Visibility::ALL.into_iter() {
                    label {
                        class: style::RADIO_LABEL,
                        input {
                            class: style::RADIO,
                            r#type: "radio",
                            name: "visibility",
                            value: {visibility.as_str()},
                            checked: {form.visibility == visibility},
                        }
                        {visibility_label(visibility)}
                    }
                }
            }
            button { class: style::BUTTON, r#type: "submit", "Create repository" }
        }
    }
}

fn visibility_label(visibility: Visibility) -> &'static str {
    match visibility {
        Visibility::Public => "Public: anyone can see and clone this repository.",
        Visibility::Private => "Private: only you can see and clone this repository.",
    }
}

fn aria_invalid(error: Option<CreateRepoError>) -> &'static str {
    if error.is_some() { "true" } else { "false" }
}

fn field_error(id: &'static str, error: Option<CreateRepoError>) -> impl Render {
    html! {
        if let Some(error) = error {
            p { id: id, role: "alert", class: style::ERROR, {error.to_string()} }
        }
    }
}

// ---------------------------------------------------------------------------
// Profile page
// ---------------------------------------------------------------------------

/// `GET /{owner}`: who `owner` is and their repositories as cards. Their own
/// profile shows every repository; anyone else's only the public ones.
async fn profile_page(
    State(state): State<AppState>,
    CurrentUser(viewer): CurrentUser,
    Path(owner): Path<String>,
) -> Response {
    let owner = match db::auth::user_by_username(&state.db, &owner).await {
        Ok(Some(owner)) => owner,
        Ok(None) => return not_found(&viewer),
        Err(err) => return internal_error(err),
    };
    let mut repos = match repos::repos_owned_by(&state.db, owner.id).await {
        Ok(repos) => repos,
        Err(err) => return internal_error(err),
    };
    let own = viewer.id == owner.id;
    if !own {
        repos.retain(|repo| repo.visibility == Visibility::Public);
    }

    page(Some(&viewer), html! {
        div {
            class: style::PROFILE_HEADER,
            span {
                class: style::AVATAR,
                aria_hidden: "true",
                {initial(&owner.username)}
            }
            div {
                class: "min-w-0",
                h1 { class: style::PROFILE_NAME, {owner.username.as_str()} }
                p {
                    class: style::MUTED,
                    "Joined "
                    time {
                        datetime: {owner.created_at.to_rfc3339()},
                        {owner.created_at.format("%b %-d, %Y")}
                    }
                }
            }
        }
        {repo_list(&owner.username, &repos, own)}
    })
    .into_response()
}

/// The first letter of `username`, upper-cased, for the avatar circle.
fn initial(username: &str) -> String {
    username.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default()
}

fn not_found(viewer: &User) -> Response {
    (
        StatusCode::NOT_FOUND,
        page(Some(viewer), html! {
            h1 { class: style::H1, "Not found" }
            p { class: style::MUTED, "There is no user by that name." }
        }),
    )
        .into_response()
}

/// `owner`'s repositories under a "Repositories" heading, one card each.
/// `own` is whether the viewer is `owner`: then a "New" button sits next to
/// the heading, and an empty list is a card pointing at the "new repository"
/// form.
pub(super) fn repo_list<'a>(owner: &'a str, repos: &'a [Repo], own: bool) -> impl Render + 'a {
    html! {
        section {
            class: "flex flex-col gap-3",
            aria_labelledby: "repos-heading",
            div {
                class: "flex items-center justify-between gap-4",
                h2 {
                    id: "repos-heading",
                    class: style::H2,
                    "Repositories "
                    span { class: style::COUNT, {repos.len()} }
                }
                if own && !repos.is_empty() {
                    a { class: style::BUTTON_SMALL, href: NEW_REPO_PAGE, "New" }
                }
            }
            if repos.is_empty() {
                div {
                    class: style::EMPTY_CARD,
                    if own {
                        p { "You don't have any repositories yet." }
                        a { class: style::BUTTON, href: NEW_REPO_PAGE, "Create a repository" }
                    } else {
                        p { {owner} " has no public repositories yet." }
                    }
                }
            } else {
                ul {
                    class: style::REPO_LIST,
                    for repo in repos.iter() {
                        li { {repo_card(owner, repo)} }
                    }
                }
            }
        }
    }
}

/// One repository as a card that links to its page: name, visibility,
/// description and creation date.
fn repo_card<'a>(owner: &'a str, repo: &'a Repo) -> impl Render + 'a {
    let private = repo.visibility == Visibility::Private;
    html! {
        a {
            class: style::REPO_CARD,
            href: {repo_page(owner, &repo.name)},
            div {
                class: "flex items-center justify-between gap-3",
                h3 { class: style::REPO_CARD_TITLE, {repo.name.as_str()} }
                if private {
                    span { class: style::BADGE_ACCENT, "Private" }
                } else {
                    span { class: style::BADGE, "Public" }
                }
            }
            if repo.description.is_empty() {
                p { class: "text-sm italic text-ink-muted", "No description" }
            } else {
                p { class: style::REPO_CARD_DESCRIPTION, {repo.description.as_str()} }
            }
            p {
                class: "text-xs text-ink-muted",
                "Created "
                time {
                    datetime: {repo.created_at.to_rfc3339()},
                    {repo.created_at.format("%b %-d, %Y")}
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Repository page
// ---------------------------------------------------------------------------

/// Placeholder until repositories can be browsed: shows whose repository this
/// is and the URL to clone it from.
async fn repo_page_view(
    CurrentUser(user): CurrentUser,
    headers: HeaderMap,
    Path((owner, repo)): Path<(String, String)>,
) -> Response {
    let clone_url = clone_url(&headers, &owner, &repo);
    page(Some(&user), html! {
        h1 {
            class: style::H1,
            {owner.as_str()}
            " / "
            strong { {repo.as_str()} }
        }
        if let Some(url) = clone_url.as_deref() {
            label { class: style::LABEL, r#for: "clone-url", "Clone over HTTP" }
            input {
                class: style::INPUT,
                r#type: "text",
                id: "clone-url",
                value: {url},
                readonly: true,
            }
        }
        p { class: style::MUTED, "This repository is empty." }
    })
    .into_response()
}

/// `http://{host}/{owner}/{repo}.git`, from the request's `Host` header.
fn clone_url(headers: &HeaderMap, owner: &str, repo: &str) -> Option<String> {
    let host = headers.get(axum::http::header::HOST)?.to_str().ok()?;
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    Some(format!("http://{host}/{owner}/{repo}.git"))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// A `303 See Other` for a plain form post, `HX-Redirect` for htmx (see `auth.rs`).
fn redirect(headers: &HeaderMap, to: &str) -> Response {
    if is_htmx(headers) {
        match HeaderValue::from_str(to) {
            Ok(value) => {
                let mut response = StatusCode::OK.into_response();
                response.headers_mut().insert("HX-Redirect", value);
                response
            }
            Err(err) => internal_error(err),
        }
    } else {
        Redirect::to(to).into_response()
    }
}

fn internal_error(err: impl std::fmt::Display) -> Response {
    tracing::error!("repo: {err}");
    (StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong").into_response()
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;

    fn repo(id: i64, name: &str, description: &str, visibility: Visibility) -> Repo {
        Repo {
            id,
            name: name.into(),
            path: format!("/r/ada/{name}.git"),
            remote_url: None,
            created_at: Utc::now(),
            owner_id: Some(1),
            description: description.into(),
            visibility,
        }
    }

    #[test]
    fn each_repository_is_a_card_linking_to_its_page() {
        let repos = [
            repo(1, "site", "My <site>", Visibility::Public),
            repo(2, "notes", "", Visibility::Private),
        ];
        let html = repo_list("ada", &repos, true).render();
        assert_eq!(html.matches(style::REPO_CARD).count(), 2);
        assert!(html.contains("href=\"/ada/site\""));
        assert!(html.contains("href=\"/ada/notes\""));
        assert!(html.contains("My &lt;site&gt;"));
        assert!(html.contains("No description"));
        assert!(html.contains(">Public<"));
        assert!(html.contains(">Private<"));
        assert!(!html.contains("any repositories yet"));
    }

    #[test]
    fn no_repositories_shows_an_empty_card() {
        let html = repo_list("ada", &[], true).render();
        assert!(html.contains("any repositories yet"));
        assert!(html.contains(&format!("href=\"{NEW_REPO_PAGE}\"")));
        assert!(!html.contains(style::REPO_CARD));
    }

    #[test]
    fn someone_elses_empty_list_offers_no_new_button() {
        let html = repo_list("bob", &[], false).render();
        assert!(html.contains("bob has no public repositories yet."));
        assert!(!html.contains(NEW_REPO_PAGE));
    }

    async fn get_page(app: &Router, uri: &str, cookie: &str) -> (StatusCode, String) {
        use axum::{body::{Body, to_bytes}, http::{Request, header}};
        use tower::ServiceExt;

        let request = Request::get(uri)
            .header(header::COOKIE, cookie)
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn profile_shows_private_repositories_only_to_their_owner() {
        use crate::test_util::{TempDir, session_cookie, test_db, test_user};

        let db = test_db().await;
        let root = TempDir::new();
        let ada = test_user(&db, "ada").await;
        let bob = test_user(&db, "bob").await;
        for (name, visibility) in [("site", Visibility::Public), ("diary", Visibility::Private)] {
            let req = CreateRepoRequest { name: name.into(), visibility, ..Default::default() };
            repos::create_repo(&db, root.path(), &ada, req).await.unwrap();
        }
        let app = router().with_state(AppState { db: db.clone(), repos_root: root.path().into(), hook_secret: None });

        let (status, html) = get_page(&app, "/ada", &session_cookie(&db, &ada).await).await;
        assert_eq!(status, StatusCode::OK);
        assert!(html.contains("href=\"/ada/site\""));
        assert!(html.contains("href=\"/ada/diary\""));

        let bob_cookie = session_cookie(&db, &bob).await;
        let (status, html) = get_page(&app, "/ada", &bob_cookie).await;
        assert_eq!(status, StatusCode::OK);
        assert!(html.contains("href=\"/ada/site\""));
        assert!(!html.contains("diary"));

        let (status, _) = get_page(&app, "/nobody", &bob_cookie).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}

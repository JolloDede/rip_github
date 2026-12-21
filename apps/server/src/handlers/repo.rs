//! Creating a repository from the browser, and the repository page it leads to.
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
    REPO_PAGE_ROUTE, Visibility, repo_page,
};
use rip_templating::{Render, html};

use super::{CurrentUser, auth::is_htmx, layout::page, style};
use crate::{
    AppState,
    db::models::{Repo, User},
    repos::{self, CreateRepoFailure},
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(NEW_REPO_PAGE, get(new_repo_page).post(new_repo))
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
// Repository list
// ---------------------------------------------------------------------------

/// `owner`'s repositories under a "Your repositories" heading, one card each,
/// or a card pointing at the "new repository" form when there are none.
pub(super) fn repo_list<'a>(owner: &'a str, repos: &'a [Repo]) -> impl Render + 'a {
    html! {
        section {
            class: "flex flex-col gap-3",
            aria_labelledby: "repos-heading",
            div {
                class: "flex items-center justify-between gap-4",
                h2 { id: "repos-heading", class: style::H2, "Your repositories" }
                if !repos.is_empty() {
                    a { class: style::BUTTON, href: NEW_REPO_PAGE, "New" }
                }
            }
            if repos.is_empty() {
                div {
                    class: style::EMPTY_CARD,
                    p { "You don't have any repositories yet." }
                    a { class: style::BUTTON, href: NEW_REPO_PAGE, "Create a repository" }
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

/// Placeholder until repositories can be browsed: shows whose repository this is.
async fn repo_page_view(
    CurrentUser(user): CurrentUser,
    Path((owner, repo)): Path<(String, String)>,
) -> Response {
    page(Some(&user), html! {
        h1 {
            class: style::H1,
            {owner.as_str()}
            " / "
            strong { {repo.as_str()} }
        }
        p { class: style::MUTED, "This repository is empty." }
    })
    .into_response()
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
        let html = repo_list("ada", &repos).render();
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
        let html = repo_list("ada", &[]).render();
        assert!(html.contains("any repositories yet"));
        assert!(html.contains(&format!("href=\"{NEW_REPO_PAGE}\"")));
        assert!(!html.contains(style::REPO_CARD));
    }
}

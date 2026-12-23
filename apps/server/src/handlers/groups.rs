//! Groups: named collections of repositories from any owner.
//!
//! | Route                                        | What it does                       |
//! |----------------------------------------------|------------------------------------|
//! | `GET /groups`                                | the groups the visitor may see     |
//! | `GET, POST /groups/new`                      | make a group                       |
//! | `GET /groups/{owner}/{group}`                | its repositories                   |
//! | `POST /groups/{owner}/{group}/repos`         | add a repository                   |
//! | `POST /groups/{owner}/{group}/repos/{id}/remove` | take a repository out          |
//! | `GET, POST /groups/{owner}/{group}/settings` | who can see the group              |
//! | `POST /groups/{owner}/{group}/delete`        | delete the group                   |
//!
//! Groups follow the access rules of repositories: a public group is for
//! anyone, a private one for its owner, and to everyone else it is a `404`.
//! Being in a group gives no access to a repository. Each visitor sees only
//! the repositories they could open anyway, and nothing says that others are
//! left out.

use axum::{
    Form, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use chrono::Utc;
use rip_api::{
    CreateRepoError, REPO_DESCRIPTION_MAX, REPO_NAME_MAX, Visibility, user_page,
    validate_repo_name,
};
use rip_templating::{Render, html};
use serde::Deserialize;

use super::{
    CurrentUser,
    browse::SettingsForm,
    layout::{page, wide_page},
    repo::{repo_card, visibility_options},
    style,
};
use crate::{
    AppState,
    access::{self, Access, Action},
    db::{
        Db,
        groups::{self, OwnedGroup},
        models::User,
        repos::{self, OwnedRepo},
    },
};

pub const GROUPS_PAGE: &str = "/groups";
pub const NEW_GROUP_PAGE: &str = "/groups/new";

/// Repositories the "add" field suggests. Others can still be typed.
const SUGGESTIONS_MAX: usize = 200;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(GROUPS_PAGE, get(groups_page))
        .route(NEW_GROUP_PAGE, get(new_group_page).post(new_group))
        .route("/groups/{owner}/{group}", get(group_page))
        .route("/groups/{owner}/{group}/repos", post(add_repo))
        .route("/groups/{owner}/{group}/repos/{id}/remove", post(remove_repo))
        .route("/groups/{owner}/{group}/settings", get(settings).post(save_settings))
        .route("/groups/{owner}/{group}/delete", post(delete_group))
}

fn group_url(owner: &str, name: &str) -> String {
    format!("{GROUPS_PAGE}/{owner}/{name}")
}

impl OwnedGroup {
    fn url(&self) -> String {
        group_url(&self.owner_username, &self.group.name)
    }
}

// ---------------------------------------------------------------------------
// Access
// ---------------------------------------------------------------------------

/// The group, if `user` may see it; otherwise the `404` page.
async fn visible_group(
    db: &Db,
    user: Option<&User>,
    owner: &str,
    name: &str,
) -> Result<OwnedGroup, Response> {
    groups::find(db, owner, name)
        .await
        .map_err(internal_error)?
        .filter(|found| access::may_see_group(user, &found.group))
        .ok_or_else(|| not_found(user))
}

/// The group, if `user` owns it; otherwise the `404` page.
async fn own_group(db: &Db, user: &User, owner: &str, name: &str) -> Result<OwnedGroup, Response> {
    let found = visible_group(db, Some(user), owner, name).await?;
    if access::owns_group(Some(user), &found.group) {
        Ok(found)
    } else {
        Err(not_found(Some(user)))
    }
}

/// Leaves only the repositories `user` could open.
fn readable(user: Option<&User>, mut repos: Vec<OwnedRepo>) -> Vec<OwnedRepo> {
    repos.retain(|found| access::decide(user, Some(&found.repo), Action::Read) == Access::Allow);
    repos
}

// ---------------------------------------------------------------------------
// All groups
// ---------------------------------------------------------------------------

async fn groups_page(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
) -> Result<Response, Response> {
    let user = user.map(|CurrentUser(user)| user);
    let user = user.as_ref();
    let mut groups = groups::all(&state.db).await.map_err(internal_error)?;
    groups.retain(|found| access::may_see_group(user, &found.group));

    Ok(page(user, html! {
        div {
            class: "flex items-center justify-between gap-4",
            h1 { class: style::H1, "Groups" }
            if user.is_some() {
                a { class: style::BUTTON_SMALL, href: NEW_GROUP_PAGE, "New group" }
            }
        }
        if groups.is_empty() {
            div {
                class: style::EMPTY_CARD,
                p { "There are no groups yet. A group collects repositories from any owner." }
            }
        } else {
            ul {
                class: style::REPO_LIST,
                for found in groups.iter() {
                    li { {group_card(found)} }
                }
            }
        }
    })
    .into_response())
}

fn group_card(found: &OwnedGroup) -> impl Render + '_ {
    let title = format!("{} / {}", found.owner_username, found.group.name);
    html! {
        a {
            class: style::REPO_CARD,
            href: {found.url()},
            div {
                class: "flex items-center justify-between gap-3",
                h2 { class: style::REPO_CARD_TITLE, {title.as_str()} }
                {visibility_badge(found.group.visibility)}
            }
            if !found.group.description.is_empty() {
                p { class: style::REPO_CARD_DESCRIPTION, {found.group.description.as_str()} }
            }
        }
    }
}

fn visibility_badge(visibility: Visibility) -> impl Render {
    html! {
        if visibility == Visibility::Private {
            span { class: style::BADGE_ACCENT, "Private" }
        } else {
            span { class: style::BADGE, "Public" }
        }
    }
}

// ---------------------------------------------------------------------------
// New group
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct NewGroupForm {
    name: String,
    description: String,
    visibility: Visibility,
}

async fn new_group_page(CurrentUser(user): CurrentUser) -> Response {
    new_group_markup(&user, &NewGroupForm::default(), None)
}

async fn new_group(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Form(form): Form<NewGroupForm>,
) -> Result<Response, Response> {
    let form = NewGroupForm {
        name: form.name.trim().to_string(),
        description: form.description.trim().to_string(),
        visibility: form.visibility,
    };
    if let Err(error) = validate(&form) {
        let page = new_group_markup(&user, &form, Some(&error));
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
    }
    let created = groups::create(
        &state.db,
        user.id,
        &form.name,
        &form.description,
        form.visibility,
        Utc::now(),
    )
    .await
    .map_err(internal_error)?;
    Ok(match created {
        Some(group) => Redirect::to(&group_url(&user.username, &group.name)).into_response(),
        None => {
            let page = new_group_markup(&user, &form, Some("You already have a group with this name."));
            (StatusCode::CONFLICT, page).into_response()
        }
    })
}

/// The rules of repository names and descriptions, worded for groups.
fn validate(form: &NewGroupForm) -> Result<(), String> {
    validate_repo_name(&form.name).map_err(|err| match err {
        CreateRepoError::NameEmpty => "Group name is required.".to_string(),
        CreateRepoError::NameTooLong => {
            format!("Group name can be at most {REPO_NAME_MAX} characters.")
        }
        _ => "Group name can only contain ASCII letters, digits, '-', '_' and '.', and cannot \
              start with '.' or end with '.git'."
            .to_string(),
    })?;
    if form.description.chars().count() > REPO_DESCRIPTION_MAX {
        return Err(format!("Description can be at most {REPO_DESCRIPTION_MAX} characters."));
    }
    Ok(())
}

fn new_group_markup(user: &User, form: &NewGroupForm, error: Option<&str>) -> Response {
    page(Some(user), html! {
        h1 { class: style::H1, "Create a new group" }
        form {
            class: style::FORM,
            method: "post",
            action: NEW_GROUP_PAGE,
            if let Some(error) = error {
                p { role: "alert", class: style::ERROR, {error} }
            }
            label { class: style::LABEL, r#for: "name", "Group name" }
            input {
                class: style::INPUT,
                r#type: "text",
                id: "name",
                name: "name",
                value: {form.name.as_str()},
                maxlength: {REPO_NAME_MAX},
                autocomplete: "off",
                autofocus: true,
                required: true,
                aria_describedby: "name-help",
            }
            small {
                id: "name-help",
                class: style::HELP,
                "Letters, digits, '-', '_' and '.'; may not start with '.' or end with '.git'."
            }
            label { class: style::LABEL, r#for: "description", "Description (optional)" }
            input {
                class: style::INPUT,
                r#type: "text",
                id: "description",
                name: "description",
                value: {form.description.as_str()},
                maxlength: {REPO_DESCRIPTION_MAX},
            }
            {visibility_options(form.visibility, visibility_label)}
            button { class: style::BUTTON, r#type: "submit", "Create group" }
        }
        p { class: style::MUTED, a { class: style::LINK, href: GROUPS_PAGE, "Cancel" } }
    })
    .into_response()
}

fn visibility_label(visibility: Visibility) -> &'static str {
    match visibility {
        Visibility::Public => {
            "Public: anyone can see this group. Private repositories in it stay hidden from people who cannot open them."
        }
        Visibility::Private => "Private: only you can see this group.",
    }
}

// ---------------------------------------------------------------------------
// One group
// ---------------------------------------------------------------------------

async fn group_page(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Response, Response> {
    let user = user.map(|CurrentUser(user)| user);
    let found = visible_group(&state.db, user.as_ref(), &owner, &name).await?;
    group_markup(&state.db, user.as_ref(), &found, "", None).await
}

/// The group's page. `typed` and `error` are a refused "add" form.
async fn group_markup(
    db: &Db,
    user: Option<&User>,
    found: &OwnedGroup,
    typed: &str,
    error: Option<&str>,
) -> Result<Response, Response> {
    let owner = access::owns_group(user, &found.group);
    let members = groups::repos(db, found.group.id).await.map_err(internal_error)?;
    let members = readable(user, members);
    let mut suggestions = Vec::new();
    if owner {
        suggestions = readable(user, repos::all(db).await.map_err(internal_error)?);
        suggestions.retain(|repo| !members.contains(repo));
        suggestions.truncate(SUGGESTIONS_MAX);
    }
    let url = found.url();
    let add_url = format!("{url}/repos");

    Ok(wide_page(user, html! {
        {group_header(found, owner, false)}
        if owner {
            form {
                class: "flex flex-wrap items-center gap-2",
                method: "post",
                action: {add_url.as_str()},
                input {
                    class: "min-w-0 flex-1 rounded-control border border-line bg-surface px-3 py-1.5 text-sm text-ink placeholder:text-ink-muted focus:outline-none focus:border-accent focus:ring-2 focus:ring-accent/30",
                    r#type: "text",
                    name: "repo",
                    value: {typed},
                    list: "repo-suggestions",
                    placeholder: "owner/repository",
                    aria_label: "Repository to add",
                    autocomplete: "off",
                    required: true,
                }
                datalist {
                    id: "repo-suggestions",
                    for repo in suggestions.iter() {
                        option { value: {full_name(repo)} }
                    }
                }
                button { class: style::BUTTON_SMALL, r#type: "submit", "Add repository" }
            }
            if let Some(error) = error {
                p { role: "alert", class: style::ERROR, {error} }
            }
        }
        if members.is_empty() {
            div {
                class: style::EMPTY_CARD,
                p { "There are no repositories to show in this group." }
            }
        } else {
            ul {
                class: style::REPO_LIST,
                for repo in members.iter() {
                    li {
                        class: "flex items-center gap-3",
                        div {
                            class: "min-w-0 flex-1",
                            {repo_card(&repo.owner_username, &repo.repo, &full_name(repo))}
                        }
                        if owner || owns_repo(user, repo) {
                            form {
                                method: "post",
                                action: {format!("{url}/repos/{}/remove", repo.repo.id)},
                                button {
                                    class: style::BUTTON_SECONDARY,
                                    r#type: "submit",
                                    aria_label: {format!("Remove {}", full_name(repo))},
                                    "Remove"
                                }
                            }
                        }
                    }
                }
            }
        }
    })
    .into_response())
}

fn full_name(repo: &OwnedRepo) -> String {
    format!("{}/{}", repo.owner_username, repo.repo.name)
}

fn owns_repo(user: Option<&User>, repo: &OwnedRepo) -> bool {
    user.is_some_and(|user| Some(user.id) == repo.repo.owner_id)
}

/// Title, description and, for the group's owner, the tabs.
fn group_header(found: &OwnedGroup, owner: bool, settings: bool) -> impl Render + '_ {
    let url = found.url();
    let settings_url = format!("{url}/settings");
    html! {
        div {
            class: "flex flex-col gap-3",
            h1 {
                class: style::REPO_TITLE,
                a { class: "text-ink-muted hover:text-accent hover:underline", href: GROUPS_PAGE, "Groups" }
                span { class: "text-ink-muted", aria_hidden: "true", "/" }
                a {
                    class: "text-ink-muted hover:text-accent hover:underline",
                    href: {user_page(&found.owner_username)},
                    {found.owner_username.as_str()}
                }
                span { class: "text-ink-muted", aria_hidden: "true", "/" }
                a { class: "font-bold text-ink hover:text-accent", href: {url.as_str()}, {found.group.name.as_str()} }
                {visibility_badge(found.group.visibility)}
            }
            if !found.group.description.is_empty() {
                p { class: style::MUTED, {found.group.description.as_str()} }
            }
            if owner {
                nav {
                    class: style::TABS,
                    aria_label: "Group",
                    a {
                        class: {if settings { style::TAB } else { style::TAB_ACTIVE }},
                        href: {url.as_str()},
                        aria_current: {if settings { "false" } else { "page" }},
                        "Repositories"
                    }
                    a {
                        class: {if settings { style::TAB_ACTIVE } else { style::TAB }},
                        href: {settings_url.as_str()},
                        aria_current: {if settings { "page" } else { "false" }},
                        "Settings"
                    }
                }
            }
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AddRepoForm {
    /// `owner/name`.
    repo: String,
}

async fn add_repo(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path((owner, name)): Path<(String, String)>,
    Form(form): Form<AddRepoForm>,
) -> Result<Response, Response> {
    let found = own_group(&state.db, &user, &owner, &name).await?;
    let typed = form.repo.trim();
    let mut repo = None;
    if let Some((repo_owner, repo_name)) = typed.split_once('/') {
        (_, repo) = access::authorize(&state.db, Some(&user), repo_owner, repo_name, Action::Read)
            .await
            .map_err(internal_error)?;
    }
    let Some(repo) = repo else {
        // The same answer for a missing repository and someone's private one.
        let error = "There is no such repository, or you do not have access to it. Write it as owner/repository.";
        let page = group_markup(&state.db, Some(&user), &found, typed, Some(error)).await?;
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
    };
    groups::add_repo(&state.db, found.group.id, repo.id, Utc::now())
        .await
        .map_err(internal_error)?;
    Ok(Redirect::to(&found.url()).into_response())
}

/// For the group's owner, and for a repository's owner who does not want it in
/// the group.
async fn remove_repo(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path((owner, name, repo_id)): Path<(String, String, i64)>,
) -> Result<Response, Response> {
    let found = visible_group(&state.db, Some(&user), &owner, &name).await?;
    let members = groups::repos(&state.db, found.group.id).await.map_err(internal_error)?;
    let allowed = readable(Some(&user), members).iter().any(|repo| {
        repo.repo.id == repo_id
            && (access::owns_group(Some(&user), &found.group) || owns_repo(Some(&user), repo))
    });
    if !allowed {
        return Err(not_found(Some(&user)));
    }
    groups::remove_repo(&state.db, found.group.id, repo_id)
        .await
        .map_err(internal_error)?;
    Ok(Redirect::to(&found.url()).into_response())
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

async fn settings(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Response, Response> {
    let found = own_group(&state.db, &user, &owner, &name).await?;
    let url = found.url();
    Ok(wide_page(Some(&user), html! {
        {group_header(&found, true, true)}
        form {
            class: style::FORM,
            method: "post",
            action: {format!("{url}/settings")},
            h2 { class: style::H2, "Access" }
            {visibility_options(found.group.visibility, visibility_label)}
            button { class: style::BUTTON, r#type: "submit", "Save" }
        }
        details {
            class: "rounded-card border border-line bg-surface p-6 shadow-card",
            summary { class: "cursor-pointer font-medium text-danger", "Delete this group" }
            form {
                class: "mt-4 flex flex-col items-start gap-3",
                method: "post",
                action: {format!("{url}/delete")},
                p { class: style::MUTED, "This cannot be undone. The repositories themselves are kept." }
                button { class: style::BUTTON_SMALL, r#type: "submit", "Delete group" }
            }
        }
    })
    .into_response())
}

async fn save_settings(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path((owner, name)): Path<(String, String)>,
    Form(form): Form<SettingsForm>,
) -> Result<Response, Response> {
    let found = own_group(&state.db, &user, &owner, &name).await?;
    groups::set_visibility(&state.db, found.group.id, form.visibility)
        .await
        .map_err(internal_error)?;
    Ok(Redirect::to(&format!("{}/settings", found.url())).into_response())
}

async fn delete_group(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Response, Response> {
    let found = own_group(&state.db, &user, &owner, &name).await?;
    groups::delete(&state.db, found.group.id).await.map_err(internal_error)?;
    Ok(Redirect::to(GROUPS_PAGE).into_response())
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn not_found(user: Option<&User>) -> Response {
    (
        StatusCode::NOT_FOUND,
        page(user, html! {
            h1 { class: style::H1, "Not found" }
            p {
                class: style::MUTED,
                "This group does not exist, or you do not have access to it. "
                a { class: style::LINK, href: GROUPS_PAGE, "All groups" }
            }
        }),
    )
        .into_response()
}

fn internal_error(err: impl std::fmt::Display) -> Response {
    tracing::error!("groups: {err}");
    (StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong").into_response()
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, header},
    };
    use rip_api::CreateRepoRequest;
    use tower::ServiceExt;

    use super::*;
    use crate::{
        repos::create_repo,
        test_util::{TempDir, session_cookie, test_db, test_user},
    };

    struct Setup {
        db: Db,
        app: Router,
        ada: String,
        bob: String,
        _root: TempDir,
    }

    /// ada and bob each own a public `site` and a private `secret-<name>`.
    async fn setup() -> Setup {
        let db = test_db().await;
        let root = TempDir::new();
        let mut cookies = Vec::new();
        for username in ["ada", "bob"] {
            let user = test_user(&db, username).await;
            for (name, visibility) in [
                ("site".to_string(), Visibility::Public),
                (format!("secret-{username}"), Visibility::Private),
            ] {
                let req = CreateRepoRequest { name, visibility, ..Default::default() };
                create_repo(&db, root.path(), &user, req).await.unwrap();
            }
            cookies.push(session_cookie(&db, &user).await);
        }
        let bob = cookies.pop().unwrap();
        let ada = cookies.pop().unwrap();
        // The whole site's router, so clashing routes would show.
        let app = super::super::router().with_state(AppState {
            db: db.clone(),
            repos_root: root.path().into(),
            hook_secret: None,
        });
        Setup { db, app, ada, bob, _root: root }
    }

    impl Setup {
        async fn send(&self, request: Request<Body>) -> (StatusCode, String) {
            let response = self.app.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (status, String::from_utf8(body.to_vec()).unwrap())
        }

        async fn get(&self, uri: &str, cookie: &str) -> (StatusCode, String) {
            self.send(Request::get(uri).header(header::COOKIE, cookie).body(Body::empty()).unwrap()).await
        }

        async fn post(&self, uri: &str, cookie: &str, body: &str) -> (StatusCode, String) {
            self.send(
                Request::post(uri)
                    .header(header::COOKIE, cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
        }

        async fn repo_id(&self, name: &str) -> i64 {
            let (id,): (i64,) = sqlx::query_as("SELECT id FROM repo WHERE name = ?")
                .bind(name)
                .fetch_one(&self.db)
                .await
                .unwrap();
            id
        }
    }

    const TOOLS: &str = "/groups/ada/tools";

    #[tokio::test]
    async fn a_group_holds_repositories_of_several_owners() {
        let s = setup().await;
        assert_eq!(s.post(NEW_GROUP_PAGE, &s.ada, "name=tools&description=My+tools").await.0, StatusCode::SEE_OTHER);
        for repo in ["ada/site", "bob/site", "ada/secret-ada", "bob/site"] {
            let (status, _) = s.post(&format!("{TOOLS}/repos"), &s.ada, &format!("repo={repo}")).await;
            assert_eq!(status, StatusCode::SEE_OTHER, "{repo}");
        }

        let (status, html) = s.get(TOOLS, &s.ada).await;
        assert_eq!(status, StatusCode::OK);
        for repo in ["/ada/site", "/bob/site", "/ada/secret-ada"] {
            assert_eq!(html.matches(&format!("href=\"{repo}\"")).count(), 1, "{repo}");
        }

        // Others see the group without the private repository.
        for cookie in ["", s.bob.as_str()] {
            let (status, html) = s.get(TOOLS, cookie).await;
            assert_eq!(status, StatusCode::OK);
            assert!(html.contains("href=\"/bob/site\""));
            assert!(!html.contains("secret"), "{html}");
            assert!(!html.contains("Add repository"));
        }
        assert!(s.get(GROUPS_PAGE, "").await.1.contains(&format!("href=\"{TOOLS}\"")));
    }

    #[tokio::test]
    async fn someone_elses_private_repository_cannot_be_added_or_noticed() {
        let s = setup().await;
        s.post(NEW_GROUP_PAGE, &s.ada, "name=tools").await;
        assert!(!s.get(TOOLS, &s.ada).await.1.contains("secret-bob"));

        let url = format!("{TOOLS}/repos");
        let (status, private) = s.post(&url, &s.ada, "repo=bob/secret-bob").await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let (status, missing) = s.post(&url, &s.ada, "repo=bob/secret-nope").await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(private.replace("secret-bob", "X"), missing.replace("secret-nope", "X"));
        assert_eq!(s.post(&url, &s.ada, "repo=nonsense").await.0, StatusCode::UNPROCESSABLE_ENTITY);

        // A repository made private later disappears for the group's owner too.
        s.post(&url, &s.ada, "repo=bob/site").await;
        assert_eq!(s.post("/bob/site/settings", &s.bob, "visibility=private").await.0, StatusCode::SEE_OTHER);
        assert!(!s.get(TOOLS, &s.ada).await.1.contains("bob/site"));
        assert!(s.get(TOOLS, &s.bob).await.1.contains("href=\"/bob/site\""));
    }

    #[tokio::test]
    async fn a_private_group_exists_only_for_its_owner() {
        let s = setup().await;
        s.post(NEW_GROUP_PAGE, &s.ada, "name=tools&visibility=private").await;
        s.post(&format!("{TOOLS}/repos"), &s.ada, "repo=bob/site").await;
        assert_eq!(s.get(TOOLS, &s.ada).await.0, StatusCode::OK);
        assert!(s.get(GROUPS_PAGE, &s.ada).await.1.contains(TOOLS));
        for cookie in ["", s.bob.as_str()] {
            assert_eq!(s.get(TOOLS, cookie).await.0, StatusCode::NOT_FOUND);
            assert!(!s.get(GROUPS_PAGE, cookie).await.1.contains(TOOLS));
        }

        // Public after a change in its settings.
        let settings = format!("{TOOLS}/settings");
        assert_eq!(s.post(&settings, &s.bob, "visibility=public").await.0, StatusCode::NOT_FOUND);
        assert_eq!(s.post(&settings, &s.ada, "visibility=public").await.0, StatusCode::SEE_OTHER);
        assert_eq!(s.get(TOOLS, "").await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn only_the_owner_changes_a_group() {
        let s = setup().await;
        s.post(NEW_GROUP_PAGE, &s.ada, "name=tools").await;
        let repos = format!("{TOOLS}/repos");
        s.post(&repos, &s.ada, "repo=ada/site").await;
        s.post(&repos, &s.ada, "repo=bob/site").await;
        s.post("/bob/site/settings", &s.bob, "visibility=public").await;

        assert_eq!(s.post(&repos, &s.bob, "repo=bob/site").await.0, StatusCode::NOT_FOUND);
        assert_eq!(s.get(&format!("{TOOLS}/settings"), &s.bob).await.0, StatusCode::NOT_FOUND);
        assert_eq!(s.post(&format!("{TOOLS}/delete"), &s.bob, "").await.0, StatusCode::NOT_FOUND);

        // bob may take out his own repository, but not ada's.
        let members = groups::repos(&s.db, 1).await.unwrap();
        let id = |owner: &str| members.iter().find(|r| r.owner_username == owner).unwrap().repo.id;
        let remove = |id: i64| format!("{TOOLS}/repos/{id}/remove");
        assert_eq!(s.post(&remove(id("ada")), &s.bob, "").await.0, StatusCode::NOT_FOUND);
        assert_eq!(s.post(&remove(id("bob")), &s.bob, "").await.0, StatusCode::SEE_OTHER);
        assert_eq!(groups::repos(&s.db, 1).await.unwrap().len(), 1);
        assert_eq!(s.post(&remove(id("ada")), &s.ada, "").await.0, StatusCode::SEE_OTHER);

        // Deleting the group keeps the repositories.
        s.post(&repos, &s.ada, "repo=ada/secret-ada").await;
        assert_eq!(s.post(&format!("{TOOLS}/delete"), &s.ada, "").await.0, StatusCode::SEE_OTHER);
        assert_eq!(s.get(TOOLS, &s.ada).await.0, StatusCode::NOT_FOUND);
        assert!(s.repo_id("secret-ada").await > 0);
    }

    #[tokio::test]
    async fn group_names_are_checked_and_unique_per_owner() {
        let s = setup().await;
        assert_eq!(s.post(NEW_GROUP_PAGE, "", "name=tools").await.0, StatusCode::SEE_OTHER);
        assert!(groups::all(&s.db).await.unwrap().is_empty());
        for name in ["", "a%2Fb", ".x"] {
            let (status, html) = s.post(NEW_GROUP_PAGE, &s.ada, &format!("name={name}")).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{name}");
            assert!(html.contains("role=\"alert\""));
        }
        assert_eq!(s.post(NEW_GROUP_PAGE, &s.ada, "name=Tools").await.0, StatusCode::SEE_OTHER);
        assert_eq!(s.post(NEW_GROUP_PAGE, &s.ada, "name=tools").await.0, StatusCode::CONFLICT);
        assert_eq!(s.post(NEW_GROUP_PAGE, &s.bob, "name=tools").await.0, StatusCode::SEE_OTHER);
    }
}

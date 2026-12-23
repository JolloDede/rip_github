//! The code browser: a repository's files, READMEs and history, read with
//! [`rip_browse`].
//!
//! | Route                                  | Page                                  |
//! |----------------------------------------|---------------------------------------|
//! | `/{owner}/{repo}`                      | root of the default branch + README   |
//! | `/{owner}/{repo}/tree/{ref}/{path}`    | a directory                           |
//! | `/{owner}/{repo}/blob/{ref}/{path}`    | a file                                |
//! | `/{owner}/{repo}/raw/{ref}/{path}`     | a file's bytes                        |
//! | `/{owner}/{repo}/commits[/{ref}/{path}]` | the commit log, `?page=N`           |
//! | `/{owner}/{repo}/commit/{hash}`        | one commit                            |
//! | `/{owner}/{repo}/refs`                 | every branch and tag                  |
//! | `/{owner}/{repo}/settings`             | who can see it; for its owner only    |
//!
//! Rules every route follows:
//!
//! * The repository is looked up in the database first. A repository that
//!   does not exist, and a private one the visitor does not own, are both a
//!   `404`, so the answer does not tell anyone a private repository exists.
//! * Text from the URL is never handed to `rev-parse`. `{ref}` is matched
//!   against the repository's real branch and tag names (the longest one that
//!   fits wins, so `feature/login/src/lib.rs` finds branch `feature/login`),
//!   or must be a full 40-character commit hash; `{hash}` on the commit page
//!   must be 7 to 40 hex digits. The crate is then asked about the resolved
//!   commit hash only.
//! * The log has a fixed page size and a highest page number, and stops
//!   offering older pages once the crate cuts a long path search short.
//!
//! The git reads are blocking, so each page is built on the blocking pool.

use axum::{
    Form, Router,
    extract::{FromRequestParts, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use rip_api::{REPO_PAGE_ROUTE, Visibility, repo_page, user_page};
use rip_browse::{
    CommitSummary, EntryKind, Error as BrowseError, File, FileContent, RefKind, RefNames, Repo,
    TreeEntry,
};
use rip_templating::{Raw, Render, html};
use serde::Deserialize;

use super::{
    CurrentUser,
    clone_urls::CloneUrls,
    layout::wide_page,
    markdown::{self, LinkBase},
    repo::{visibility_label, visibility_options},
    style,
};
use crate::{
    AppState,
    access::{self, Access, Action},
    db::{self, models::User, repos::OwnedRepo},
};

/// Commits on one page of the log.
pub const LOG_PAGE_SIZE: usize = 30;

/// The highest log page, so a request cannot make the server walk an
/// unbounded part of the history just to skip it.
pub const LOG_MAX_PAGE: usize = 100;

/// Branches, and tags, in the ref picker; `/{owner}/{repo}/refs` lists them all.
const REF_MENU_MAX: usize = 50;

/// Lines of one file shown on a page. Every line is a table row, so a small file
/// of blank lines would otherwise become a huge page.
const CODE_LINES_MAX: usize = 10_000;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(REPO_PAGE_ROUTE, get(overview))
        .route("/{owner}/{repo}/refs", get(all_refs))
        .route("/{owner}/{repo}/settings", get(settings).post(save_settings))
        .route("/{owner}/{repo}/tree/{*rest}", get(tree))
        .route("/{owner}/{repo}/blob/{*rest}", get(blob))
        .route("/{owner}/{repo}/raw/{*rest}", get(raw))
        .route("/{owner}/{repo}/commits", get(commits_default))
        .route("/{owner}/{repo}/commits/{*rest}", get(commits))
        .route("/{owner}/{repo}/commit/{id}", get(commit))
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn overview(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Response {
    browse(state, user, &headers, owner, name, |cx| {
        let Some(at) = cx.default_at()? else {
            return Ok(cx.page(Tab::Code, empty_repo_markup(cx)));
        };
        tree_page(cx, &at, b"")
    })
    .await
}

async fn all_refs(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Response {
    browse(state, user, &headers, owner, name, refs_page).await
}

async fn tree(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    RestPath { owner, name, rest }: RestPath,
) -> Response {
    browse(state, user, &headers, owner, name, move |cx| {
        let (at, path) = cx.resolve(&rest)?;
        tree_page(cx, &at, &path)
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct BlobQuery {
    /// `?plain=1` shows a Markdown file's source instead of rendering it.
    plain: Option<String>,
}

async fn blob(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    RestPath { owner, name, rest }: RestPath,
    Query(query): Query<BlobQuery>,
) -> Response {
    let plain = query.plain.is_some_and(|v| v != "0");
    browse(state, user, &headers, owner, name, move |cx| {
        let (at, path) = cx.resolve(&rest)?;
        blob_page(cx, &at, &path, plain)
    })
    .await
}

async fn raw(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    RestPath { owner, name, rest }: RestPath,
) -> Response {
    browse(state, user, &headers, owner, name, move |cx| {
        let (at, path) = cx.resolve(&rest)?;
        raw_file(cx, &at, &path)
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LogQuery {
    page: Option<usize>,
}

async fn commits_default(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Query(query): Query<LogQuery>,
) -> Response {
    browse(state, user, &headers, owner, name, move |cx| {
        let Some(at) = cx.default_at()? else {
            return Ok(cx.page(Tab::Commits, empty_repo_markup(cx)));
        };
        commits_page(cx, &at, b"", query.page)
    })
    .await
}

async fn commits(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    RestPath { owner, name, rest }: RestPath,
    Query(query): Query<LogQuery>,
) -> Response {
    browse(state, user, &headers, owner, name, move |cx| {
        let (at, path) = cx.resolve(&rest)?;
        commits_page(cx, &at, &path, query.page)
    })
    .await
}

async fn commit(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    Path((owner, name, id)): Path<(String, String, String)>,
) -> Response {
    browse(state, user, &headers, owner, name, move |cx| {
        commit_page(cx, &id)
    })
    .await
}

/// The Settings tab. Only the owner has one; for anyone else it does not exist.
async fn settings(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Response {
    browse(state, user, &headers, owner, name, |cx| {
        if !cx.is_owner() {
            return Err(PageError::NotFound);
        }
        let visibility = if cx.private { Visibility::Private } else { Visibility::Public };
        Ok(cx.page(Tab::Settings, html! {
            form {
                class: style::FORM,
                method: "post",
                action: {format!("{}/settings", cx.base())},
                h2 { class: style::H2, "Access" }
                {visibility_options(visibility, visibility_label)}
                button { class: style::BUTTON, r#type: "submit", "Save" }
            }
        }))
    })
    .await
}

/// What the settings form sends. A missing or unknown visibility is refused,
/// so a broken request never makes something private public.
#[derive(Debug, Deserialize)]
pub(super) struct SettingsForm {
    pub visibility: Visibility,
}

async fn save_settings(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path((owner, name)): Path<(String, String)>,
    Form(form): Form<SettingsForm>,
) -> Response {
    let found = match db::repos::repo_by_owner_and_name(&state.db, &owner, &name).await {
        Ok(found) => found,
        Err(err) => return internal_error(Some(&user), err),
    };
    // Whoever may push, which is the owner, may change it.
    let Some(found) = found.filter(|found| {
        access::decide(Some(&user), Some(&found.repo), Action::Write) == Access::Allow
    }) else {
        return not_found(Some(&user));
    };
    if let Err(err) = db::repos::set_visibility(&state.db, found.repo.id, form.visibility).await {
        return internal_error(Some(&user), err);
    }
    let page = repo_page(&found.owner_username, &found.repo.name);
    Redirect::to(&format!("{page}/settings")).into_response()
}

/// `{owner}`, `{repo}` and the `{*rest}` after `/{kind}/`, read from the URI
/// itself: axum refuses a capture that does not decode to UTF-8, and `rest`
/// is decoded to bytes instead so file names that are not UTF-8 can be named.
struct RestPath {
    owner: String,
    name: String,
    rest: Vec<u8>,
}

impl FromRequestParts<AppState> for RestPath {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &AppState) -> Result<Self, Response> {
        let not_found = || (StatusCode::NOT_FOUND, "Not found").into_response();
        let path = parts.uri.path().strip_prefix('/').ok_or_else(not_found)?;
        let mut segments = path.splitn(4, '/');
        let (Some(owner), Some(name), Some(_kind), Some(rest)) = (
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next(),
        ) else {
            return Err(not_found());
        };
        let owner = String::from_utf8(percent_decode(owner)).map_err(|_| not_found())?;
        let name = String::from_utf8(percent_decode(name)).map_err(|_| not_found())?;
        Ok(RestPath {
            owner,
            name,
            rest: percent_decode(rest),
        })
    }
}

// ---------------------------------------------------------------------------
// Repository lookup and access
// ---------------------------------------------------------------------------

/// Why a page could not be shown.
#[derive(Debug)]
enum PageError {
    /// No such repository (or not visible to this visitor), ref, path or commit.
    NotFound,
    /// The URL names the wrong kind of page, such as `tree` for a file.
    Redirect(String),
    Internal(String),
}

impl From<BrowseError> for PageError {
    fn from(err: BrowseError) -> Self {
        if err.is_not_found() {
            PageError::NotFound
        } else {
            PageError::Internal(err.to_string())
        }
    }
}

/// Everything a page knows about the repository it shows.
struct Cx {
    user: Option<User>,
    owner: String,
    owner_id: Option<i64>,
    urls: CloneUrls,
    name: String,
    description: String,
    private: bool,
    repo: Repo,
}

/// Looks the repository up, checks the visitor may see it, opens it, and
/// runs `build` on the blocking pool.
async fn browse<F>(
    state: AppState,
    user: Option<CurrentUser>,
    headers: &HeaderMap,
    owner: String,
    name: String,
    build: F,
) -> Response
where
    F: FnOnce(&Cx) -> Result<Response, PageError> + Send + 'static,
{
    let user = user.map(|CurrentUser(user)| user);
    // `/{owner}/{name}.git` is the clone URL; show the repository for it too.
    let name = name.strip_suffix(".git").unwrap_or(&name);
    let found = match db::repos::repo_by_owner_and_name(&state.db, &owner, name).await {
        Ok(found) => found,
        Err(err) => return internal_error(user.as_ref(), err),
    };
    // The same rule as git over HTTP and SSH.
    let readable = |found: &OwnedRepo| {
        access::decide(user.as_ref(), Some(&found.repo), Action::Read) == Access::Allow
    };
    let Some(found) = found.filter(readable) else {
        return not_found(user.as_ref());
    };

    let viewer = user.clone();
    let urls = CloneUrls::new(headers, &found.owner_username, &found.repo.name);
    let result = tokio::task::spawn_blocking(move || {
        let cx = open(found, viewer, urls)?;
        build(&cx)
    })
    .await;

    match result {
        Ok(Ok(response)) => response,
        Ok(Err(PageError::NotFound)) => not_found(user.as_ref()),
        Ok(Err(PageError::Redirect(to))) => Redirect::to(&to).into_response(),
        Ok(Err(PageError::Internal(err))) => internal_error(user.as_ref(), err),
        Err(err) => internal_error(user.as_ref(), err),
    }
}

fn open(found: OwnedRepo, user: Option<User>, urls: CloneUrls) -> Result<Cx, PageError> {
    let OwnedRepo {
        repo,
        owner_username,
    } = found;
    let path = std::path::Path::new(&repo.path);
    if !path.is_dir() {
        tracing::warn!(
            "{owner_username}/{}: {} is missing on disk",
            repo.name,
            repo.path
        );
        return Err(PageError::NotFound);
    }
    Ok(Cx {
        user,
        owner: owner_username,
        owner_id: repo.owner_id,
        urls,
        private: repo.visibility == rip_api::Visibility::Private,
        description: repo.description,
        name: repo.name,
        repo: Repo::open(path)?,
    })
}

// ---------------------------------------------------------------------------
// Refs
// ---------------------------------------------------------------------------

/// The revision a page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
struct At {
    /// What goes in URLs and the ref picker: a branch or tag name, or a full hash.
    rev: String,
    /// Full hash of the commit it leads to; the only revision handed to the crate.
    commit: String,
    /// Whether `rev` is a commit hash rather than a branch or tag.
    detached: bool,
}

impl At {
    /// The ref picker's label: the branch or tag, or a short hash.
    fn label(&self) -> &str {
        if self.detached {
            &self.rev[..7]
        } else {
            &self.rev
        }
    }
}

/// The branches and tags the ref picker offers, at most [`REF_MENU_MAX`] each.
struct Refs {
    branches: RefNames,
    tags: RefNames,
}

impl Cx {
    fn refs(&self) -> Result<Refs, PageError> {
        Ok(Refs {
            branches: self.repo.branch_names(REF_MENU_MAX)?,
            tags: self.repo.tag_names(REF_MENU_MAX)?,
        })
    }

    /// The default branch, or `None` for an empty repository.
    fn default_at(&self) -> Result<Option<At>, PageError> {
        let Some(rev) = self.repo.default_rev()? else {
            return Ok(None);
        };
        let commit = self.repo.commit_id(&rev)?;
        let detached = rev == "HEAD";
        let rev = if detached { commit.clone() } else { rev };
        Ok(Some(At {
            rev,
            commit,
            detached,
        }))
    }

    /// Splits `{ref}/{path}` from a URL with [`Repo::split_rev_path`]; see the module docs.
    fn resolve(&self, rest: &[u8]) -> Result<(At, Vec<u8>), PageError> {
        let found = self.repo.split_rev_path(rest)?.ok_or(PageError::NotFound)?;
        let at = At {
            detached: found.kind == RefKind::Commit,
            rev: found.name,
            commit: found.commit,
        };
        Ok((at, found.path))
    }

    fn is_owner(&self) -> bool {
        self.user.as_ref().is_some_and(|user| Some(user.id) == self.owner_id)
    }

    fn base(&self) -> String {
        repo_page(&self.owner, &self.name)
    }

    fn url(&self, kind: &str, rev: &str, path: &[u8]) -> String {
        let mut url = format!("{}/{kind}/{}", self.base(), encode(rev.as_bytes()));
        if !path.is_empty() {
            url.push('/');
            url.push_str(&encode(path));
        }
        url
    }

    fn page(&self, tab: Tab, body: impl Render) -> Response {
        wide_page(
            self.user.as_ref(),
            html! {
                {repo_header(self, tab)}
                {body}
            },
        )
        .into_response()
    }
}

fn is_hex(text: impl AsRef<[u8]>) -> bool {
    text.as_ref().iter().all(u8::is_ascii_hexdigit)
}

/// Decodes `%XX` escapes to bytes; anything malformed is kept as it is.
fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Code,
    Commits,
    Settings,
}

fn tree_page(cx: &Cx, at: &At, path: &[u8]) -> Result<Response, PageError> {
    let entries = match cx.repo.tree(&at.commit, path) {
        Ok(entries) => entries,
        Err(BrowseError::WrongKind { .. }) => {
            return Err(PageError::Redirect(cx.url("blob", &at.rev, path)));
        }
        Err(err) => return Err(err.into()),
    };
    let refs = cx.refs()?;
    let latest = cx
        .repo
        .log(&at.commit, path, 0, 1)?
        .commits
        .into_iter()
        .next();
    let readme = cx.repo.readme(&at.commit, path)?;
    let readme_html = readme
        .as_ref()
        .filter(|readme| readme.is_markdown)
        .and_then(|readme| Some(render_markdown(cx, at, &readme.file, readme.file.text()?)));
    let readme_raw = readme
        .as_ref()
        .map(|readme| cx.url("raw", &at.rev, &readme.file.path_bytes))
        .unwrap_or_default();
    let parent = parent_dir(path);

    Ok(cx.page(
        Tab::Code,
        html! {
            div {
                class: style::TOOLBAR,
                {ref_picker(cx, &refs, at, "tree", path)}
                {breadcrumbs(cx, at, path)}
                div {
                    class: "ml-auto flex gap-2",
                    {clone_menu(cx)}
                    a {
                        class: style::BUTTON_SECONDARY,
                        href: {cx.url("commits", &at.rev, path)},
                        span { aria_hidden: "true", {Raw(ICON_HISTORY)} }
                        "History"
                    }
                }
            }
            section {
                class: style::PANEL,
                if let Some(commit) = &latest {
                    {latest_commit(cx, commit)}
                }
                if let Some(parent) = parent {
                    div {
                        class: style::LIST_ROW,
                        span { class: style::ENTRY_ICON, aria_hidden: "true", {Raw(ICON_DIR)} }
                        a {
                            class: style::ENTRY_LINK,
                            href: {tree_link(cx, at, parent)},
                            aria_label: "Parent directory",
                            ".."
                        }
                    }
                }
                for entry in &entries {
                    {entry_row(cx, at, entry)}
                }
                if entries.is_empty() {
                    p { class: style::PANEL_NOTE, "This directory is empty." }
                }
            }
            if let Some(readme) = &readme {
                section {
                    class: style::PANEL,
                    id: "readme",
                    div {
                        class: style::PANEL_HEADER,
                        span { aria_hidden: "true", {Raw(ICON_BOOK)} }
                        a {
                            class: "font-medium text-ink hover:text-accent",
                            href: {cx.url("blob", &at.rev, &readme.file.path_bytes)},
                            {readme.file.name.as_str()}
                        }
                    }
                    match (&readme_html, readme.file.text()) {
                        (Some(html), _) => div {
                            class: "markdown",
                            {Raw(html.as_str())}
                        },
                        (None, Some(text)) => {code_view(text, &readme_raw)},
                        _ => p { class: style::PANEL_NOTE, "The README is not a text file." },
                    }
                }
            }
        },
    ))
}

fn blob_page(cx: &Cx, at: &At, path: &[u8], plain: bool) -> Result<Response, PageError> {
    let file = match cx.repo.file(&at.commit, path) {
        Ok(file) => file,
        Err(BrowseError::WrongKind { .. }) => {
            return Err(PageError::Redirect(tree_link(cx, at, path)));
        }
        Err(err) => return Err(err.into()),
    };
    let refs = cx.refs()?;
    let latest = cx
        .repo
        .log(&at.commit, &file.path_bytes, 0, 1)?
        .commits
        .into_iter()
        .next();
    let is_markdown = is_markdown(&file.name);
    let rendered = match file.text() {
        Some(text) if is_markdown && !plain => Some(render_markdown(cx, at, &file, text)),
        _ => None,
    };
    let lines = file.text().map(line_count);
    let blob_url = cx.url("blob", &at.rev, &file.path_bytes);
    let raw_url = cx.url("raw", &at.rev, &file.path_bytes);

    Ok(cx.page(Tab::Code, html! {
        div {
            class: style::TOOLBAR,
            {ref_picker(cx, &refs, at, "blob", &file.path_bytes)}
            {breadcrumbs(cx, at, &file.path_bytes)}
            div {
                class: "ml-auto flex gap-2",
                a {
                    class: style::BUTTON_SECONDARY,
                    href: {cx.url("raw", &at.rev, &file.path_bytes)},
                    "Raw"
                }
                a {
                    class: style::BUTTON_SECONDARY,
                    href: {cx.url("commits", &at.rev, &file.path_bytes)},
                    span { aria_hidden: "true", {Raw(ICON_HISTORY)} }
                    "History"
                }
            }
        }
        section {
            class: style::PANEL,
            if let Some(commit) = &latest {
                {latest_commit(cx, commit)}
            }
            div {
                class: style::PANEL_HEADER,
                if let Some(lines) = lines {
                    span { {lines} if lines == 1 { " line" } else { " lines" } }
                    span { aria_hidden: "true", "·" }
                }
                span { {human_size(file.size)} }
                if file.kind == EntryKind::Executable {
                    span { class: style::BADGE, "executable" }
                }
                if file.kind == EntryKind::Symlink {
                    span { class: style::BADGE, "symlink" }
                }
                if is_markdown && file.text().is_some() {
                    div {
                        class: "ml-auto flex gap-3",
                        a {
                            class: {if plain { style::LINK } else { "font-medium text-ink" }},
                            href: {blob_url.as_str()},
                            aria_current: {if plain { "false" } else { "page" }},
                            "Preview"
                        }
                        a {
                            class: {if plain { "font-medium text-ink" } else { style::LINK }},
                            href: {format!("{blob_url}?plain=1")},
                            aria_current: {if plain { "page" } else { "false" }},
                            "Code"
                        }
                    }
                }
            }
            match (&rendered, &file.content) {
                (Some(html), _) => div { class: "markdown", {Raw(html.as_str())} },
                (None, FileContent::Text(text)) => {code_view(text, &raw_url)},
                (None, FileContent::Binary) => p {
                    class: style::PANEL_NOTE,
                    "Binary file, not shown. "
                    a { class: style::LINK, href: {cx.url("raw", &at.rev, &file.path_bytes)}, "View raw" }
                },
                (None, FileContent::TooLarge) => p {
                    class: style::PANEL_NOTE,
                    "This file is too large to show. "
                    a { class: style::LINK, href: {cx.url("raw", &at.rev, &file.path_bytes)}, "View raw" }
                },
            }
        }
    }))
}

fn raw_file(cx: &Cx, at: &At, path: &[u8]) -> Result<Response, PageError> {
    let file = match cx.repo.file(&at.commit, path) {
        Ok(file) => file,
        Err(BrowseError::WrongKind { .. }) => {
            return Err(PageError::Redirect(tree_link(cx, at, path)));
        }
        Err(err) => return Err(err.into()),
    };
    let bytes = match file.content {
        FileContent::Text(text) => text.into_bytes(),
        FileContent::Binary | FileContent::TooLarge => {
            match cx.repo.raw(&at.commit, &file.path_bytes) {
                Ok(bytes) => bytes,
                // Over `rip_browse::MAX_RAW_SIZE`.
                Err(BrowseError::TooLarge { .. }) => {
                    return Ok((
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "This file is too large to download here.",
                    )
                        .into_response());
                }
                Err(err) => return Err(err.into()),
            }
        }
    };
    let content_type = raw_content_type(&file.name, &bytes);
    let mut response = (StatusCode::OK, bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    // Repository content runs on this site's origin: never let a browser
    // treat it as a page with scripts.
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"),
    );
    Ok(response)
}

fn commits_page(cx: &Cx, at: &At, path: &[u8], page: Option<usize>) -> Result<Response, PageError> {
    let page = page.unwrap_or(1);
    if !(1..=LOG_MAX_PAGE).contains(&page) {
        return Err(PageError::NotFound);
    }
    let refs = cx.refs()?;
    let log = cx
        .repo
        .log(&at.commit, path, (page - 1) * LOG_PAGE_SIZE, LOG_PAGE_SIZE)?;
    if log.commits.is_empty() && page > 1 {
        return Err(PageError::NotFound);
    }
    let no_commits = log.commits.is_empty();
    let days = group_by_day(&log.commits);
    let here = cx.url("commits", &at.rev, path);
    let newer = (page > 1).then(|| {
        if page == 2 {
            here.clone()
        } else {
            format!("{here}?page={}", page - 1)
        }
    });
    let truncated = log.truncated;
    let older = (log.has_more && !truncated && page < LOG_MAX_PAGE)
        .then(|| format!("{here}?page={}", page + 1));

    Ok(cx.page(Tab::Commits, html! {
        div {
            class: style::TOOLBAR,
            {ref_picker(cx, &refs, at, "commits", path)}
            if !path.is_empty() {
                span { class: style::MUTED, "History for" }
                {breadcrumbs(cx, at, path)}
            }
        }
        if no_commits {
            section {
                class: style::PANEL,
                p { class: style::PANEL_NOTE, "No commits changed this path." }
            }
        }
        for (day, commits) in &days {
            div {
                class: "flex flex-col gap-2",
                h2 { class: style::LOG_DAY, "Commits on " {day.as_str()} }
                section {
                    class: style::PANEL,
                    for commit in commits.iter() {
                        {log_row(cx, commit, path)}
                    }
                }
            }
        }
        if truncated {
            p {
                class: "text-center text-sm text-ink-muted",
                "The history is too long to search further for this path."
            }
        }
        if newer.is_some() || older.is_some() {
            nav {
                class: style::PAGER,
                aria_label: "Pages",
                if let Some(newer) = &newer {
                    a { class: style::BUTTON_SECONDARY, href: {newer.as_str()}, rel: "prev", "Newer" }
                }
                if let Some(older) = &older {
                    a { class: style::BUTTON_SECONDARY, href: {older.as_str()}, rel: "next", "Older" }
                }
            }
        }
    }))
}

/// Every branch and tag, for repositories with more than the ref picker offers.
fn refs_page(cx: &Cx) -> Result<Response, PageError> {
    let branches = cx.repo.branch_names(usize::MAX)?;
    let tags = cx.repo.tag_names(usize::MAX)?;
    let lists = [("Branches", &branches), ("Tags", &tags)];
    Ok(cx.page(Tab::Code, html! {
        for (title, refs) in lists.iter() {
            section {
                class: style::PANEL,
                h2 { class: style::PANEL_HEADER, {*title} " " span { class: style::COUNT, {refs.total} } }
                for name in &refs.names {
                    div {
                        class: style::LIST_ROW,
                        a { class: style::ENTRY_LINK, href: {cx.url("tree", name, b"")}, {name.as_str()} }
                        if refs.head.as_ref() == Some(name) {
                            span { class: style::BADGE, "default" }
                        }
                    }
                }
                if refs.names.is_empty() {
                    p { class: style::PANEL_NOTE, "None yet." }
                }
            }
        }
    }))
}

fn commit_page(cx: &Cx, id: &str) -> Result<Response, PageError> {
    if !(7..=40).contains(&id.len()) || !is_hex(id) {
        return Err(PageError::NotFound);
    }
    let commit = cx.repo.commit(id)?;
    if commit.id != id {
        // An abbreviated hash: show the page under its full one.
        return Err(PageError::Redirect(format!(
            "{}/commit/{}",
            cx.base(),
            commit.id
        )));
    }
    let same_committer = commit.committer.name == commit.author.name
        && commit.committer.email == commit.author.email;

    Ok(cx.page(Tab::Commits, html! {
        section {
            class: style::PANEL,
            div {
                class: "flex flex-wrap items-start justify-between gap-3 border-b border-line px-4 py-4",
                h1 { class: "text-lg font-semibold text-ink break-words", {commit.summary.as_str()} }
                a {
                    class: style::BUTTON_SECONDARY,
                    href: {cx.url("tree", &commit.id, b"")},
                    "Browse files"
                }
            }
            if !commit.body.is_empty() {
                div { class: "border-b border-line", p { class: style::COMMIT_BODY, {commit.body.as_str()} } }
            }
            dl {
                class: style::META_GRID,
                dt { class: style::META_LABEL, "Author" }
                dd {
                    strong { class: "font-medium", {commit.author.name.as_str()} }
                    " "
                    span { class: "text-ink-muted", "<" {commit.author.email.as_str()} ">" }
                    " · "
                    time {
                        datetime: {commit.author.time.to_rfc3339()},
                        title: {full_date(&commit.author.time)},
                        {short_date(&commit.author.time)}
                    }
                }
                if !same_committer {
                    dt { class: style::META_LABEL, "Committer" }
                    dd {
                        strong { class: "font-medium", {commit.committer.name.as_str()} }
                        " "
                        span { class: "text-ink-muted", "<" {commit.committer.email.as_str()} ">" }
                        " · "
                        time {
                            datetime: {commit.committer.time.to_rfc3339()},
                            title: {full_date(&commit.committer.time)},
                            {short_date(&commit.committer.time)}
                        }
                    }
                }
                dt { class: style::META_LABEL, "Commit" }
                dd { code { class: "font-mono text-xs break-all", {commit.id.as_str()} } }
                dt {
                    class: style::META_LABEL,
                    if commit.parents.len() == 1 { "Parent" } else { "Parents" }
                }
                dd {
                    class: "flex flex-wrap gap-2",
                    if commit.parents.is_empty() {
                        span { class: "text-ink-muted", "None, this is the first commit." }
                    }
                    for parent in &commit.parents {
                        a {
                            class: "font-mono text-xs text-accent hover:underline",
                            href: {format!("{}/commit/{parent}", cx.base())},
                            {&parent[..7]}
                        }
                    }
                }
            }
        }
    }))
}

// ---------------------------------------------------------------------------
// Components
// ---------------------------------------------------------------------------

fn repo_header(cx: &Cx, tab: Tab) -> impl Render + '_ {
    let base = cx.base();
    let commits = format!("{base}/commits");
    let settings = format!("{base}/settings");
    html! {
        div {
            class: "flex flex-col gap-3",
            h1 {
                class: style::REPO_TITLE,
                a { class: "text-ink-muted hover:text-accent hover:underline", href: {user_page(&cx.owner)}, {cx.owner.as_str()} }
                span { class: "text-ink-muted", aria_hidden: "true", "/" }
                a { class: "font-bold text-ink hover:text-accent", href: {base.as_str()}, {cx.name.as_str()} }
                span { class: style::BADGE, if cx.private { "Private" } else { "Public" } }
            }
            if !cx.description.is_empty() {
                p { class: style::MUTED, {cx.description.as_str()} }
            }
            nav {
                class: style::TABS,
                aria_label: "Repository",
                a {
                    class: {if tab == Tab::Code { style::TAB_ACTIVE } else { style::TAB }},
                    href: {base.as_str()},
                    aria_current: {if tab == Tab::Code { "page" } else { "false" }},
                    "Code"
                }
                a {
                    class: {if tab == Tab::Commits { style::TAB_ACTIVE } else { style::TAB }},
                    href: {commits.as_str()},
                    aria_current: {if tab == Tab::Commits { "page" } else { "false" }},
                    "Commits"
                }
                if cx.is_owner() {
                    a {
                        class: {if tab == Tab::Settings { style::TAB_ACTIVE } else { style::TAB }},
                        href: {settings.as_str()},
                        aria_current: {if tab == Tab::Settings { "page" } else { "false" }},
                        "Settings"
                    }
                }
            }
        }
    }
}

/// An empty repository. Its owner gets the commands to push to it, like
/// GitHub's quick setup, with a switch between the HTTP and SSH remotes;
/// everyone else only learns that it is empty.
fn empty_repo_markup(cx: &Cx) -> impl Render + '_ {
    let is_owner = cx.is_owner();
    let urls = cx.urls.list();
    let remote = urls.first().map_or("", |(_, url)| *url);
    html! {
        if is_owner && !remote.is_empty() {
            section {
                class: style::PANEL,
                div {
                    class: "flex flex-col gap-3 border-b border-line bg-brand-50 px-4 py-4 dark:bg-accent/10",
                    h2 { class: "font-semibold text-ink", "Quick setup" }
                    div {
                        class: "flex flex-wrap items-stretch gap-2",
                        if urls.len() > 1 {
                            div {
                                class: "flex overflow-hidden rounded-control border border-line text-sm font-medium",
                                role: "group",
                                aria_label: "Remote protocol",
                                for (i, (label, url)) in urls.iter().enumerate() {
                                    button {
                                        class: "px-3 py-1.5 text-ink-muted hover:text-accent aria-pressed:bg-accent aria-pressed:text-accent-ink",
                                        r#type: "button",
                                        data_remote: {*url},
                                        aria_pressed: {if i == 0 { "true" } else { "false" }},
                                        {*label}
                                    }
                                }
                            }
                        }
                        input {
                            class: "min-w-0 flex-1 rounded-control border border-line bg-surface px-3 py-1.5 font-mono text-sm text-ink",
                            r#type: "text",
                            id: "remote-url",
                            value: {remote},
                            readonly: true,
                            aria_label: "Remote URL",
                        }
                        button {
                            class: style::BUTTON_SECONDARY,
                            r#type: "button",
                            data_copy: "remote-url",
                            "Copy"
                        }
                    }
                    p {
                        class: style::MUTED,
                        "Over HTTP, git asks for your username and your password or a "
                        a { class: style::LINK, href: super::tokens::TOKENS_PAGE, "personal access token" }
                        ". Over SSH, add your key under "
                        a { class: style::LINK, href: super::keys::KEYS_PAGE, "SSH keys" }
                        " first."
                    }
                }
                {command_block("new-repo", "…or create a new repository on the command line", html! {
                    "echo \"# " {cx.name.as_str()} "\" >> README.md\n"
                    "git init\n"
                    "git add README.md\n"
                    "git commit -m \"first commit\"\n"
                    "git branch -M main\n"
                    "git remote add origin " span { class: "js-remote", {remote} } "\n"
                    "git push -u origin main"
                })}
                {command_block("existing-repo", "…or push an existing repository from the command line", html! {
                    "git remote add origin " span { class: "js-remote", {remote} } "\n"
                    "git branch -M main\n"
                    "git push -u origin main"
                })}
            }
            script { {Raw(COPY_SCRIPT)} }
            script { {Raw(REMOTE_SCRIPT)} }
        } else {
            section {
                class: style::PANEL,
                div {
                    class: "flex flex-col items-center gap-2 px-4 py-12 text-center",
                    h2 { class: "text-lg font-semibold text-ink", "This repository is empty." }
                    p { class: style::MUTED, "Once its owner pushes a branch, its files show up here." }
                }
            }
        }
    }
}

/// The "Clone" dropdown next to History: each clone URL with a copy button.
fn clone_menu(cx: &Cx) -> impl Render + '_ {
    let urls = cx.urls.list();
    html! {
        if !urls.is_empty() {
            details {
                class: style::DROPDOWN,
                data_dropdown: true,
                summary {
                    class: style::NAV_BUTTON,
                    "Clone"
                    span { class: style::CARET, aria_hidden: "true", "▾" }
                }
                div {
                    class: "absolute right-0 z-10 mt-2 flex w-96 max-w-[90vw] flex-col gap-3 rounded-card border border-line bg-surface p-4 shadow-card",
                    for (label, url) in urls.iter() {
                        div {
                            class: "flex flex-col gap-1",
                            label { class: "text-xs font-medium text-ink-muted", r#for: {format!("clone-{label}")}, {*label} }
                            div {
                                class: "flex gap-2",
                                input {
                                    class: "min-w-0 flex-1 rounded-control border border-line bg-surface-muted px-2 py-1 font-mono text-xs text-ink",
                                    r#type: "text",
                                    id: {format!("clone-{label}")},
                                    value: {*url},
                                    readonly: true,
                                }
                                button {
                                    class: style::BUTTON_SECONDARY,
                                    r#type: "button",
                                    data_copy: {format!("clone-{label}")},
                                    "Copy"
                                }
                            }
                        }
                    }
                }
            }
            script { {Raw(COPY_SCRIPT)} }
        }
    }
}

/// A heading, a copy button and shell commands under it.
fn command_block<'a>(id: &'a str, title: &'a str, commands: impl Render + 'a) -> impl Render + 'a {
    html! {
        div {
            class: "flex flex-col gap-2 border-b border-line px-4 py-4 last:border-b-0",
            div {
                class: "flex items-center justify-between gap-3",
                h3 { class: "text-sm font-semibold text-ink", {title} }
                button {
                    class: style::BUTTON_SECONDARY,
                    r#type: "button",
                    data_copy: {id},
                    "Copy"
                }
            }
            pre {
                class: "overflow-x-auto rounded-control bg-surface-muted px-4 py-3 font-mono text-sm leading-relaxed text-ink",
                id: {id},
                {commands}
            }
        }
    }
}

/// Copies the text (or value) of the element named by a button's
/// `data-copy`, and says so on the button for a moment. Browsers only offer
/// `navigator.clipboard` on HTTPS and localhost, so on plain HTTP the text is
/// copied from a temporary field instead.
const COPY_SCRIPT: &str = "document.querySelectorAll('[data-copy]').forEach(function(b){\
    if(b.dataset.bound)return;b.dataset.bound='1';\
    b.addEventListener('click',function(){\
    var el=document.getElementById(b.dataset.copy);\
    var text=el.value!==undefined?el.value:el.textContent;\
    var say=function(s){b.textContent=s;setTimeout(function(){b.textContent='Copy';},1500);};\
    var old=function(){var t=document.createElement('textarea');t.value=text;\
    t.style.position='fixed';t.style.opacity='0';b.parentNode.appendChild(t);t.select();\
    var ok=false;try{ok=document.execCommand('copy');}catch(e){}\
    t.remove();b.focus();say(ok?'Copied':'Copy failed');};\
    if(navigator.clipboard)navigator.clipboard.writeText(text).then(function(){say('Copied');},old);\
    else old();});});";

/// The HTTP / SSH switch on an empty repository: puts the chosen remote in
/// the URL field and every command.
const REMOTE_SCRIPT: &str = "document.querySelectorAll('[data-remote]').forEach(function(b){\
    b.addEventListener('click',function(){\
    document.querySelectorAll('[data-remote]').forEach(function(o){o.setAttribute('aria-pressed',o===b);});\
    document.getElementById('remote-url').value=b.dataset.remote;\
    document.querySelectorAll('.js-remote').forEach(function(s){s.textContent=b.dataset.remote;});});});";

/// The branch and tag dropdown. Each entry links to the same `kind` of page
/// (`tree`, `blob`, `commits`) at the same `path` on that ref.
fn ref_picker<'a>(
    cx: &'a Cx,
    refs: &'a Refs,
    at: &'a At,
    kind: &'a str,
    path: &'a [u8],
) -> impl Render + 'a {
    html! {
        details {
            class: style::DROPDOWN,
            data_dropdown: true,
            summary {
                class: style::NAV_BUTTON,
                aria_label: "Switch branch or tag",
                span { class: "text-ink-muted", aria_hidden: "true", {Raw(ICON_BRANCH)} }
                span { class: "max-w-48 truncate font-mono text-xs", {at.label()} }
                span { class: style::CARET, aria_hidden: "true", "▾" }
            }
            div {
                class: style::REF_MENU,
                p { class: style::DROPDOWN_HEADER, "Branches" }
                for branch in &refs.branches.names {
                    a {
                        class: {if !at.detached && *branch == at.rev { style::DROPDOWN_ITEM_ACTIVE } else { style::DROPDOWN_ITEM }},
                        href: {cx.url(kind, branch, path)},
                        {branch.as_str()}
                        if refs.branches.head.as_ref() == Some(branch) {
                            span { class: "ml-2 text-xs text-ink-muted", "default" }
                        }
                    }
                }
                if !refs.tags.names.is_empty() {
                    p { class: "border-y border-line px-4 py-2 text-sm text-ink-muted", "Tags" }
                    for tag in &refs.tags.names {
                        a {
                            class: {if !at.detached && *tag == at.rev { style::DROPDOWN_ITEM_ACTIVE } else { style::DROPDOWN_ITEM }},
                            href: {cx.url(kind, tag, path)},
                            {tag.as_str()}
                        }
                    }
                }
                if refs.branches.total > refs.branches.names.len() || refs.tags.total > refs.tags.names.len() {
                    a {
                        class: style::DROPDOWN_ITEM,
                        href: {format!("{}/refs", cx.base())},
                        "All " {refs.branches.total} " branches and " {refs.tags.total} " tags"
                    }
                }
            }
        }
    }
}

/// `name / dir / file`, every part but the last a link to that directory.
fn breadcrumbs<'a>(cx: &'a Cx, at: &'a At, path: &'a [u8]) -> impl Render + 'a {
    // Each part with the path up to and including it.
    let mut parts: Vec<(String, &[u8])> = Vec::new();
    let mut end = 0;
    for part in path.split(|b| *b == b'/') {
        let start = end;
        end = (start + part.len() + 1).min(path.len());
        if !part.is_empty() {
            parts.push((
                String::from_utf8_lossy(part).into_owned(),
                &path[..start + part.len()],
            ));
        }
    }
    let last = parts.len();
    html! {
        nav {
            class: style::BREADCRUMBS,
            aria_label: "Path",
            if last == 0 {
                span { class: "font-semibold text-ink", {cx.name.as_str()} }
            } else {
                a { class: "font-semibold text-accent hover:underline", href: {tree_link(cx, at, b"")}, {cx.name.as_str()} }
            }
            for (i, (part, prefix)) in parts.iter().enumerate() {
                span { class: "text-ink-muted", aria_hidden: "true", "/" }
                if i + 1 == last {
                    span { class: "font-semibold text-ink", aria_current: "page", {part.as_str()} }
                } else {
                    a { class: "text-accent hover:underline", href: {tree_link(cx, at, prefix)}, {part.as_str()} }
                }
            }
        }
    }
}

/// The header strip naming the newest commit that touched what is shown.
fn latest_commit<'a>(cx: &'a Cx, commit: &'a CommitSummary) -> impl Render + 'a {
    let url = format!("{}/commit/{}", cx.base(), commit.id);
    html! {
        div {
            class: style::PANEL_HEADER,
            strong { class: "font-medium text-ink", {commit.author.name.as_str()} }
            a {
                class: "min-w-0 flex-1 truncate text-ink-muted hover:text-accent hover:underline",
                href: {url.as_str()},
                {commit.summary.as_str()}
            }
            a { class: style::HASH, href: {url.as_str()}, {commit.short_id.as_str()} }
            time {
                class: "text-xs",
                datetime: {commit.author.time.to_rfc3339()},
                title: {full_date(&commit.author.time)},
                {short_date(&commit.author.time)}
            }
        }
    }
}

fn entry_row<'a>(cx: &'a Cx, at: &'a At, entry: &'a TreeEntry) -> impl Render + 'a {
    let (icon, href) = match entry.kind {
        EntryKind::Dir => (ICON_DIR, Some(tree_link(cx, at, &entry.path_bytes))),
        EntryKind::Submodule => (ICON_SUBMODULE, None),
        EntryKind::File | EntryKind::Executable | EntryKind::Symlink => {
            (ICON_FILE, Some(cx.url("blob", &at.rev, &entry.path_bytes)))
        }
    };
    html! {
        div {
            class: style::LIST_ROW,
            span { class: style::ENTRY_ICON, aria_hidden: "true", {Raw(icon)} }
            if let Some(href) = &href {
                a { class: style::ENTRY_LINK, href: {href.as_str()}, {entry.name.as_str()} }
            } else {
                span {
                    class: "min-w-0 flex-1 truncate text-ink",
                    {entry.name.as_str()}
                    span { class: "ml-2 font-mono text-xs text-ink-muted", "@ " {&entry.id[..7]} }
                }
            }
            if let Some(size) = entry.size {
                span { class: style::ENTRY_META, {human_size(size)} }
            }
        }
    }
}

fn log_row<'a>(cx: &'a Cx, commit: &'a CommitSummary, path: &'a [u8]) -> impl Render + 'a {
    let url = format!("{}/commit/{}", cx.base(), commit.id);
    html! {
        div {
            class: "flex items-center gap-3 border-b border-line px-4 py-3 last:border-b-0 hover:bg-surface-muted",
            div {
                class: "flex min-w-0 flex-1 flex-col gap-0.5",
                a {
                    class: "truncate font-medium text-ink hover:text-accent hover:underline",
                    href: {url.as_str()},
                    {commit.summary.as_str()}
                }
                span {
                    class: "text-xs text-ink-muted",
                    strong { class: "font-medium text-ink", {commit.author.name.as_str()} }
                    " committed "
                    time {
                        datetime: {commit.author.time.to_rfc3339()},
                        title: {full_date(&commit.author.time)},
                        {short_date(&commit.author.time)}
                    }
                }
            }
            a { class: style::HASH, href: {url.as_str()}, {commit.short_id.as_str()} }
            a {
                class: style::BUTTON_SECONDARY,
                href: {cx.url("tree", &commit.id, path)},
                title: "Browse the files at this commit",
                aria_label: "Browse files",
                {Raw(ICON_CODE)}
            }
        }
    }
}

/// File content with line numbers; `#L12` in the URL highlights line 12. Only the
/// first [`CODE_LINES_MAX`] lines, with a link to `raw_url` for the rest.
fn code_view<'a>(text: &'a str, raw_url: &'a str) -> impl Render + 'a {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let cut = text.split('\n').nth(CODE_LINES_MAX).is_some();
    html! {
        div {
            class: "overflow-x-auto",
            table {
                class: "code-view",
                tbody {
                    for (i, line) in text.split('\n').take(CODE_LINES_MAX).enumerate() {
                        tr {
                            id: {format!("L{}", i + 1)},
                            td { class: "ln", a { href: {format!("#L{}", i + 1)}, {i + 1} } }
                            td { class: "lc", {line.strip_suffix('\r').unwrap_or(line)} }
                        }
                    }
                }
            }
        }
        if cut {
            p {
                class: style::PANEL_NOTE,
                "Only the first " {CODE_LINES_MAX} " lines are shown. "
                a { class: style::LINK, href: {raw_url}, "View raw" }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------

fn not_found(user: Option<&User>) -> Response {
    (
        StatusCode::NOT_FOUND,
        wide_page(user, html! {
            section {
                class: "flex flex-col items-center gap-3 py-16 text-center",
                p { class: "font-mono text-sm font-semibold text-accent", "404" }
                h1 { class: style::H1, "Page not found" }
                p {
                    class: style::MUTED,
                    "This repository, branch, file or commit does not exist, or you do not have access to it."
                }
                a { class: style::BUTTON, href: "/", "Go home" }
            }
        }),
    )
        .into_response()
}

fn internal_error(user: Option<&User>, err: impl std::fmt::Display) -> Response {
    tracing::error!("browse: {err}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        wide_page(user, html! {
            section {
                class: "flex flex-col items-center gap-3 py-16 text-center",
                h1 { class: style::H1, "Something went wrong" }
                p { class: style::MUTED, "The page could not be loaded. Try again in a moment." }
            }
        }),
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// The tree page for `path`; the repository page itself for the root of the default view.
fn tree_link(cx: &Cx, at: &At, path: &[u8]) -> String {
    cx.url("tree", &at.rev, path)
}

fn render_markdown(cx: &Cx, at: &At, file: &File, text: &str) -> String {
    let blob = format!("{}/blob/{}", cx.base(), encode(at.rev.as_bytes()));
    let raw = format!("{}/raw/{}", cx.base(), encode(at.rev.as_bytes()));
    // Already in URL form, like the links it is joined with.
    let dir = encode(parent_dir(&file.path_bytes).unwrap_or(b""));
    markdown::render(
        text,
        &LinkBase {
            blob: &blob,
            raw: &raw,
            dir: &dir,
        },
    )
}

fn is_markdown(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

/// The directory above `path`; `None` at the root.
fn parent_dir(path: &[u8]) -> Option<&[u8]> {
    if path.is_empty() {
        return None;
    }
    Some(
        path.iter()
            .rposition(|b| *b == b'/')
            .map_or(&b""[..], |i| &path[..i]),
    )
}

fn line_count(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.strip_suffix('\n').unwrap_or(text).split('\n').count()
    }
}

/// Percent-encodes everything but unreserved characters and `/`, so branch
/// names and paths with spaces, `#`, `?` or `%` survive a round trip.
fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1024.0;
    let mut unit = 0;
    while size >= 1024.0 && unit + 1 < UNITS.len() {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
}

fn short_date(time: &chrono::DateTime<chrono::FixedOffset>) -> String {
    time.format("%b %-d, %Y").to_string()
}

fn full_date(time: &chrono::DateTime<chrono::FixedOffset>) -> String {
    time.format("%Y-%m-%d %H:%M:%S %:z").to_string()
}

/// Consecutive commits by the day they were written, in the author's time zone.
fn group_by_day(commits: &[CommitSummary]) -> Vec<(String, Vec<&CommitSummary>)> {
    let mut days: Vec<(String, Vec<&CommitSummary>)> = Vec::new();
    for commit in commits {
        let day = short_date(&commit.author.time);
        match days.last_mut() {
            Some((last, group)) if *last == day => group.push(commit),
            _ => days.push((day, vec![commit])),
        }
    }
    days
}

/// What the raw route serves a file as. Images get their type so READMEs can
/// show them; everything else is plain text or a download.
fn raw_content_type(name: &str, bytes: &[u8]) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("ico") => "image/x-icon",
        Some("svg") => "image/svg+xml",
        _ if !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok() => {
            "text/plain; charset=utf-8"
        }
        _ => "application/octet-stream",
    }
}

// Small 16×16 icons, drawn in `currentColor`.

const ICON_DIR: &str = r#"<svg class="inline size-4 text-brand-500" viewBox="0 0 16 16" fill="currentColor"><path d="M1.5 3.5A1.5 1.5 0 0 1 3 2h3.4l1.5 1.5H13a1.5 1.5 0 0 1 1.5 1.5v7A1.5 1.5 0 0 1 13 13.5H3A1.5 1.5 0 0 1 1.5 12z"/></svg>"#;
const ICON_FILE: &str = r#"<svg class="inline size-4" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"><path d="M4 1.5h5L12.5 5v9.5h-8.5z"/><path d="M9 1.5V5h3.5"/></svg>"#;
const ICON_SUBMODULE: &str = r#"<svg class="inline size-4" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3"><rect x="1.5" y="3" width="13" height="10" rx="1.5"/><path d="M5 8h6M8 5.5v5"/></svg>"#;
const ICON_BRANCH: &str = r#"<svg class="inline size-4" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><circle cx="4.5" cy="3.5" r="1.5"/><circle cx="4.5" cy="12.5" r="1.5"/><circle cx="11.5" cy="5" r="1.5"/><path d="M4.5 5v6M11.5 6.5c0 3-3.5 2.5-6.5 4.5"/></svg>"#;
const ICON_HISTORY: &str = r#"<svg class="inline size-4" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M2 8a6 6 0 1 0 1.8-4.3"/><path d="M2 2.5v3h3"/><path d="M8 5v3.2l2 1.3"/></svg>"#;
const ICON_BOOK: &str = r#"<svg class="inline size-4" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"><path d="M2 3h4a2 2 0 0 1 2 2v8.5a1.5 1.5 0 0 0-1.5-1.5H2zM14 3h-4a2 2 0 0 0-2 2v8.5a1.5 1.5 0 0 1 1.5-1.5H14z"/></svg>"#;
const ICON_CODE: &str = r#"<svg class="inline size-4" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M5.5 4.5 2 8l3.5 3.5M10.5 4.5 14 8l-3.5 3.5"/></svg>"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_files_are_cut_short() {
        let html = code_view(&"\n".repeat(CODE_LINES_MAX), "/raw").render();
        assert_eq!(html.matches("<tr").count(), CODE_LINES_MAX);
        assert!(!html.contains("View raw"));
        let html = code_view(&"\n".repeat(CODE_LINES_MAX + 1), "/raw").render();
        assert_eq!(html.matches("<tr").count(), CODE_LINES_MAX);
        assert!(html.contains("href=\"/raw\""));
    }

    #[test]
    fn urls_are_encoded() {
        assert_eq!(
            encode("feature/a b#c?d%".as_bytes()),
            "feature/a%20b%23c%3Fd%25"
        );
        assert_eq!(encode("src/lib.rs".as_bytes()), "src/lib.rs");
        assert_eq!(encode("ä".as_bytes()), "%C3%A4");
    }

    #[test]
    fn helpers() {
        assert_eq!(parent_dir(b""), None);
        assert_eq!(parent_dir(b"a"), Some(&b""[..]));
        assert_eq!(parent_dir(b"a/b/c"), Some(&b"a/b"[..]));
        assert_eq!(line_count(""), 0);
        assert_eq!(line_count("a\nb\n"), 2);
        assert_eq!(line_count("a\nb"), 2);
        assert_eq!(human_size(12), "12 B");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(raw_content_type("a.png", b"\x89PNG"), "image/png");
        assert_eq!(
            raw_content_type("a.html", b"<script>"),
            "text/plain; charset=utf-8"
        );
        assert_eq!(raw_content_type("a.bin", b"\0"), "application/octet-stream");
    }
}

/// The pages end to end: a real repository pushed with the `git` CLI, served
/// through the router.
#[cfg(test)]
mod page_tests {
    use std::{path::Path as FsPath, process::Command};

    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use rip_api::CreateRepoRequest;
    use tower::ServiceExt;

    use super::*;
    use crate::{
        repos::create_repo,
        test_util::{TempDir, session_cookie, test_db, test_user},
    };

    struct Setup {
        app: Router,
        ada_cookie: String,
        bob_cookie: String,
        _root: TempDir,
        _work: TempDir,
    }

    fn git(dir: &FsPath, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
            .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn write(dir: &FsPath, path: &str, content: &str) {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    async fn setup() -> Setup {
        let db = test_db().await;
        let root = TempDir::new();
        let ada = test_user(&db, "ada").await;
        let bob = test_user(&db, "bob").await;
        for (name, visibility) in [
            ("site", Visibility::Public),
            ("secret", Visibility::Private),
            ("empty", Visibility::Public),
        ] {
            let req = CreateRepoRequest {
                name: name.into(),
                description: format!("The {name} repo"),
                visibility,
            };
            create_repo(&db, root.path(), &ada, req).await.unwrap();
        }

        let work = TempDir::new();
        let dir = work.path();
        git(dir, &["init", "-q", "-b", "main"]);
        write(
            dir,
            "README.md",
            "# Hello site\n\nSee [setup](docs/setup.md).\n\n<script>alert(1)</script>\n",
        );
        write(dir, "src/lib.rs", "pub fn hi() {}\n// <b>not bold</b>\n");
        write(dir, "docs/setup.md", "Run it.\n");
        write(dir, "dir with space/a#b.txt", "odd name\n");
        // A file name that is not UTF-8.
        {
            use std::os::unix::ffi::OsStrExt;
            let name = std::ffi::OsStr::from_bytes(b"latin1-\xe9.txt");
            std::fs::write(dir.join(name), "caf\u{e9}\n").unwrap();
        }
        git(dir, &["add", "-A"]);
        git(
            dir,
            &["commit", "-q", "-m", "First commit", "-m", "With a body."],
        );
        git(dir, &["tag", "v1.0"]);
        git(dir, &["checkout", "-q", "-b", "feature/login"]);
        write(dir, "src/login.rs", "fn login() {}\n");
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "Add login"]);
        git(dir, &["checkout", "-q", "main"]);
        for repo in ["site", "secret"] {
            let bare = root.path().join(format!("ada/{repo}.git"));
            git(dir, &["push", "-q", bare.to_str().unwrap(), "--all"]);
            git(dir, &["push", "-q", bare.to_str().unwrap(), "--tags"]);
            git(&bare, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        }

        let app = super::super::router().with_state(AppState {
            db: db.clone(),
            repos_root: root.path().to_path_buf(),
            hook_secret: None,
        });
        Setup {
            app,
            ada_cookie: session_cookie(&db, &ada).await,
            bob_cookie: session_cookie(&db, &bob).await,
            _root: root,
            _work: work,
        }
    }

    async fn get_as(
        app: &Router,
        uri: &str,
        cookie: Option<&str>,
    ) -> (StatusCode, String, Response) {
        let mut request = Request::get(uri).header(header::HOST, "git.test:8080");
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let (parts, body) = response.into_parts();
        let body = to_bytes(body, usize::MAX).await.unwrap();
        let text = String::from_utf8_lossy(&body).into_owned();
        (status, text, Response::from_parts(parts, Body::empty()))
    }

    async fn get(app: &Router, uri: &str) -> (StatusCode, String) {
        let (status, body, _) = get_as(app, uri, None).await;
        (status, body)
    }

    #[tokio::test]
    async fn overview_shows_files_and_readme() {
        let s = setup().await;
        let (status, body) = get(&s.app, "/ada/site").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("The site repo"));
        assert!(body.contains("href=\"/ada/site/tree/main/src\""), "{body}");
        assert!(body.contains("href=\"/ada/site/blob/main/README.md\""));
        assert!(body.contains("href=\"/ada/site/tree/main/dir%20with%20space\""));
        assert!(body.contains("<h1>Hello site</h1>"), "{body}");
        assert!(body.contains("href=\"/ada/site/blob/main/docs/setup.md\""));
        // README HTML is shown as text.
        assert!(!body.contains("<script>alert"), "{body}");
        assert!(body.contains("First commit"));
        // The ref picker lists both branches and the tag.
        assert!(body.contains("href=\"/ada/site/tree/feature/login\""));
        assert!(body.contains("href=\"/ada/site/tree/v1.0\""));
        // Few enough to all be in the menu; the full list is there anyway.
        assert!(!body.contains("/ada/site/refs"));
        let (status, body) = get(&s.app, "/ada/site/refs").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("href=\"/ada/site/tree/feature/login\"") && body.contains("href=\"/ada/site/tree/v1.0\""));
        assert_eq!(get(&s.app, "/ada/secret/refs").await.0, StatusCode::NOT_FOUND);
        // Owner and repository names are matched without case.
        assert_eq!(get(&s.app, "/ADA/Site").await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn branches_with_slashes_and_odd_paths_work() {
        let s = setup().await;
        let (status, body) = get(&s.app, "/ada/site/tree/feature/login/src").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("login.rs"));
        assert!(body.contains("href=\"/ada/site/blob/feature/login/src/login.rs\""));

        let (status, body) = get(&s.app, "/ada/site/blob/main/dir%20with%20space/a%23b.txt").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("odd name"));

        // main has no login.rs.
        assert_eq!(
            get(&s.app, "/ada/site/blob/main/src/login.rs").await.0,
            StatusCode::NOT_FOUND
        );

        // Non-UTF-8 names are linked by their bytes and can be opened.
        let (_, body) = get(&s.app, "/ada/site").await;
        assert!(
            body.contains("href=\"/ada/site/blob/main/latin1-%E9.txt\""),
            "{body}"
        );
        let (status, body) = get(&s.app, "/ada/site/blob/main/latin1-%E9.txt").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("caf\u{e9}"));
    }

    #[tokio::test]
    async fn blob_escapes_code_and_raw_is_plain_text() {
        let s = setup().await;
        let (status, body) = get(&s.app, "/ada/site/blob/main/src/lib.rs").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("&lt;b&gt;not bold&lt;/b&gt;"), "{body}");
        assert!(body.contains("id=\"L2\""));

        let (status, body, response) = get_as(&s.app, "/ada/site/raw/main/README.md", None).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.starts_with("# Hello site"));
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/plain; charset=utf-8"
        );
        assert_eq!(
            response.headers()[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff"
        );
        assert!(
            response.headers()[header::CONTENT_SECURITY_POLICY]
                .to_str()
                .unwrap()
                .contains("sandbox")
        );
    }

    #[tokio::test]
    async fn wrong_page_kind_redirects() {
        let s = setup().await;
        let (_, _, response) = get_as(&s.app, "/ada/site/tree/main/README.md", None).await;
        assert!(response.status().is_redirection());
        assert_eq!(
            response.headers()[header::LOCATION],
            "/ada/site/blob/main/README.md"
        );
        let (_, _, response) = get_as(&s.app, "/ada/site/blob/main/src", None).await;
        assert_eq!(
            response.headers()[header::LOCATION],
            "/ada/site/tree/main/src"
        );
    }

    #[tokio::test]
    async fn log_and_commit_pages() {
        let s = setup().await;
        let (status, body) = get(&s.app, "/ada/site/commits/feature/login").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("Add login") && body.contains("First commit"));

        // Only commits touching the path.
        let (_, body) = get(&s.app, "/ada/site/commits/feature/login/docs").await;
        assert!(
            body.contains("First commit") && !body.contains("Add login"),
            "{body}"
        );

        let (_, body) = get(&s.app, "/ada/site/commits").await;
        let id = body.split("/ada/site/commit/").nth(1).unwrap()[..40].to_owned();
        let (status, body) = get(&s.app, &format!("/ada/site/commit/{id}")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("With a body.") && body.contains("ada@example.com"));

        // An abbreviated hash redirects to the full one.
        let (_, _, response) =
            get_as(&s.app, &format!("/ada/site/commit/{}", &id[..8]), None).await;
        assert_eq!(
            response.headers()[header::LOCATION],
            format!("/ada/site/commit/{id}").as_str()
        );

        // Browsing at a full hash works.
        assert_eq!(
            get(&s.app, &format!("/ada/site/tree/{id}/src")).await.0,
            StatusCode::OK
        );

        // Pages past the cap, or past the end, are not found.
        assert_eq!(
            get(&s.app, "/ada/site/commits/main?page=2").await.0,
            StatusCode::NOT_FOUND
        );
        let past_cap = format!("/ada/site/commits/main?page={}", LOG_MAX_PAGE + 1);
        assert_eq!(get(&s.app, &past_cap).await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn free_form_revisions_are_not_found() {
        let s = setup().await;
        for uri in [
            "/ada/site/tree/HEAD",
            "/ada/site/tree/main~1",
            "/ada/site/tree/main%5E",
            "/ada/site/blob/HEAD:README.md",
            "/ada/site/commits/@%7B-1%7D",
            "/ada/site/commit/main",
            "/ada/site/commit/HEAD~1",
            "/ada/site/commit/abc",
            "/ada/site/tree/main/../../secret",
        ] {
            assert_eq!(get(&s.app, uri).await.0, StatusCode::NOT_FOUND, "{uri}");
        }
    }

    #[tokio::test]
    async fn private_and_missing_repositories_are_not_found() {
        let s = setup().await;
        for uri in [
            "/ada/secret",
            "/ada/secret/tree/main",
            "/ada/secret/raw/main/README.md",
            "/ada/secret/commits",
        ] {
            assert_eq!(
                get(&s.app, uri).await.0,
                StatusCode::NOT_FOUND,
                "anonymous {uri}"
            );
            assert_eq!(
                get_as(&s.app, uri, Some(&s.bob_cookie)).await.0,
                StatusCode::NOT_FOUND,
                "bob {uri}"
            );
            assert_eq!(
                get_as(&s.app, uri, Some(&s.ada_cookie)).await.0,
                StatusCode::OK,
                "ada {uri}"
            );
        }
        let (_, body, _) = get_as(&s.app, "/ada/secret", Some(&s.ada_cookie)).await;
        assert!(body.contains("Private"));

        for uri in [
            "/ada/nope",
            "/nobody/site",
            "/ada/nope/tree/main",
            "/ada/site/tree/nope",
        ] {
            let (status, body) = get(&s.app, uri).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert!(body.contains("Page not found"), "{uri}");
        }
    }

    #[tokio::test]
    async fn only_the_owner_can_change_who_sees_a_repository() {
        let s = setup().await;
        let post = |cookie: &str, body: &'static str| {
            let request = Request::post("/ada/site/settings")
                .header(header::COOKIE, cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap();
            let app = s.app.clone();
            async move { app.oneshot(request).await.unwrap().status() }
        };
        let (status, body, _) = get_as(&s.app, "/ada/site/settings", Some(&s.ada_cookie)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("name=\"visibility\""));

        // Nobody else has the tab or can use its form.
        let (_, body, _) = get_as(&s.app, "/ada/site", Some(&s.bob_cookie)).await;
        assert!(!body.contains("/ada/site/settings"), "{body}");
        for cookie in [None, Some(s.bob_cookie.as_str())] {
            assert_eq!(get_as(&s.app, "/ada/site/settings", cookie).await.0, StatusCode::NOT_FOUND);
        }
        assert_eq!(post(&s.bob_cookie, "visibility=private").await, StatusCode::NOT_FOUND);
        assert_eq!(get(&s.app, "/ada/site").await.0, StatusCode::OK);

        assert_eq!(post(&s.ada_cookie, "visibility=private").await, StatusCode::SEE_OTHER);
        assert_eq!(get(&s.app, "/ada/site").await.0, StatusCode::NOT_FOUND);
        // A broken form changes nothing.
        assert_eq!(post(&s.ada_cookie, "").await, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(get(&s.app, "/ada/site").await.0, StatusCode::NOT_FOUND);
        assert_eq!(post(&s.ada_cookie, "visibility=public").await, StatusCode::SEE_OTHER);
        assert_eq!(get(&s.app, "/ada/site").await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn owner_name_links_to_their_repositories() {
        let s = setup().await;
        for uri in ["/ada/site", "/ada/site/commits", "/ada/site/refs", "/ada/empty"] {
            let (status, body, _) = get_as(&s.app, uri, Some(&s.bob_cookie)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert!(body.contains("href=\"/ada\">ada</a>"), "{uri}: {body}");
        }
    }

    #[tokio::test]
    async fn empty_repository_says_so() {
        let s = setup().await;
        let (status, body) = get(&s.app, "/ada/empty").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("This repository is empty."));
        assert!(
            !body.contains("git push"),
            "only the owner sees push commands"
        );

        let (status, body, _) = get_as(&s.app, "/ada/empty", Some(&s.ada_cookie)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("Quick setup"), "{body}");
        assert!(body.contains("git push -u origin main"));
        assert!(
            body.contains("http://git.test:8080/ada/empty.git"),
            "{body}"
        );
        // A clone URL in the address bar opens the repository.
        assert_eq!(
            get_as(&s.app, "/ada/site.git", None).await.0,
            StatusCode::OK
        );
        let (_, body) = get(&s.app, "/ada/site").await;
        assert!(
            body.contains("value=\"http://git.test:8080/ada/site.git\""),
            "{body}"
        );
        assert_eq!(get(&s.app, "/ada/empty/commits").await.0, StatusCode::OK);
        assert_eq!(
            get(&s.app, "/ada/empty/tree/main").await.0,
            StatusCode::NOT_FOUND
        );
    }
}

# Create a repository: contract

Shared by the backend and frontend work. Types live in `crates/rip_api/src/repo.rs`
(re-exported from `rip_api`), the row type in `apps/server/src/db/models.rs`, the
service function in `apps/server/src/repos.rs`.

## Routes

| Method | Path | Const | Body | Success | Owner |
|---|---|---|---|---|---|
| POST | `/api/repos` | `API_PREFIX` + `REPOS_ROUTE` | JSON `CreateRepoRequest` | `201` + JSON `RepoInfo`, `Location: /{owner}/{name}` | backend |
| GET | `/new` | `NEW_REPO_PAGE` | none | form page | frontend |
| POST | `/new` | `NEW_REPO_PAGE` | urlencoded `CreateRepoRequest` | `303` to `repo_page(owner, name)` (htmx: `HX-Redirect`) | frontend |
| GET | `/{owner}/{repo}` | `REPO_PAGE_ROUTE` | none | redirect target; a placeholder page is enough for now | frontend |

All of them need a logged-in user. HTML routes use the `CurrentUser` extractor
(redirects to `/login`). The JSON route answers `401` with
`ApiErrorBody::unauthenticated()` instead of redirecting. The owner is always
the logged-in user and is never read from the body.

`new` is now a reserved username, so `/new` cannot clash with a user page.

## Types (`rip_api`)

```rust
enum Visibility { Public /* default */, Private }   // "public" / "private" in JSON, forms and the DB

struct CreateRepoRequest {          // #[serde(default)]: missing fields take defaults
    name: String,
    description: String,            // optional, defaults to ""
    visibility: Visibility,         // optional, defaults to Public
}
impl CreateRepoRequest {
    fn normalized(self) -> Self;    // trims name and description
    fn validate(&self) -> Result<(), CreateRepoError>;
}

struct RepoInfo {                   // API response; never contains the disk path
    id: i64, owner: String /* username */, name: String, description: String,
    visibility: Visibility, html_path: String /* "/owner/name" */, created_at: DateTime<Utc>,
}

enum CreateRepoError {              // JSON code in snake_case
    NameEmpty, NameTooLong, NameInvalidChars, NameReserved,
    DescriptionTooLong, NameTaken,
}
impl CreateRepoError {
    fn field(self) -> &'static str; // "name" | "description"
    fn status(self) -> u16;         // NameTaken 409, the rest 422
    fn code(self) -> &'static str;
}                                   // Display = message to show next to the field

struct ApiErrorBody { code: String, message: String, field: Option<String> }
// From<CreateRepoError>, ::unauthenticated() (401), ::internal() (500)
```

Helpers: `repo_page(owner, name)`, `repos_root()` (env `RIP_REPOS_ROOT`, default
`target/repos`), `repo_disk_path(root, owner, name)` = `<root>/<owner>/<name>.git`.

## Validation rules

Applied to the trimmed values (`normalized()` first):

- name: 1 to 100 characters (`REPO_NAME_MAX`), only ASCII letters, digits, `-`, `_`, `.`;
  must not start with `.`; must not end with `.git` (any case).
- description: at most 350 characters (`REPO_DESCRIPTION_MAX`).
- name unique per owner, ignoring case: enforced by the DB index
  `repo_owner_name_unique`, reported as `NameTaken`.

The form may add matching HTML attributes (`required`, `maxlength`,
`pattern="[A-Za-z0-9._-]+"`), but the server check is the one that counts.

## Database

Migration `20261216000001_repo_owner_description_visibility` adds to `repo`:
`owner_id INTEGER NULL REFERENCES "user"(id) ON DELETE CASCADE`,
`description TEXT NOT NULL DEFAULT ''`,
`visibility TEXT NOT NULL DEFAULT 'public' CHECK (visibility IN ('public','private'))`,
plus unique indexes `repo_owner_name_unique (owner_id, name COLLATE NOCASE)` and
`repo_path_unique (path)`. `owner_id` is nullable only for rows older than the
migration; every new repository sets it.

`models::Repo` gained `owner_id: Option<i64>`, `description: String`,
`visibility: rip_api::Visibility` (binds and decodes directly with sqlx).
`AppState` gained `repos_root: PathBuf`.

## Service function (backend implements, frontend calls)

```rust
// apps/server/src/repos.rs
pub async fn create_repo(db: &Db, repos_root: &Path, owner: &User, req: CreateRepoRequest)
    -> Result<Repo, CreateRepoFailure>;            // validates, then todo!()
pub enum CreateRepoFailure { Rejected(CreateRepoError), Internal(anyhow::Error) }
pub fn repo_info(repo: &Repo, owner_username: &str) -> RepoInfo;   // done
```

Steps: normalize and validate; insert the row with `path` = absolute
`repo_disk_path(repos_root, &owner.username, &name)`; `git init --bare` there
(creating parent dirs); insert and init in one transaction, committed only
after the init succeeds. A unique violation on the name index becomes
`Rejected(NameTaken)`.

Handlers map `Rejected(e)` to `e.status()` with `ApiErrorBody::from(e)` (API) or
the form re-rendered with `e.to_string()` next to `e.field()` (HTML), and
`Internal` to `500` with `ApiErrorBody::internal()` after logging it.
A JSON body that does not parse as a `CreateRepoRequest` gets axum's status for
it (`400`, `415` or `422`) with an `ApiErrorBody` whose code is `invalid_body`.
The API checks the session before the body, so a logged-out request is always `401`.
An existing directory at the target path is never reused or removed: that is
`Internal`, and the row is rolled back.

## Split

- Backend: `create_repo`, the `POST /api/repos` handler in `apps/server/src/api/`,
  JSON `401` handling, tests (DB + temp dir for the bare repo).
- Frontend: `GET`/`POST /new` in a new `apps/server/src/handlers/repo.rs` following
  the style of `handlers/auth.rs` (plain form plus `hx-post`), a "New repository"
  link on the home page, and a placeholder `/{owner}/{repo}` page. It calls
  `crate::repos::create_repo`. Until the backend lands it already returns
  validation errors but panics on a valid request, so test the form's error
  rendering with invalid input.

//! Creating a repository: routes, request and response bodies, validation and
//! errors, shared by the JSON API and the HTML form.
//!
//! The same [`CreateRepoRequest`] is read from a JSON body at
//! `POST {API_PREFIX}{REPOS_ROUTE}` and from the urlencoded form at
//! `POST {NEW_REPO_PAGE}`, so both paths validate the same way.

use std::{
    env, fmt,
    path::{Path, PathBuf},
    str::FromStr,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

/// `POST`: create a repository for the logged-in user, body is a
/// [`CreateRepoRequest`] as JSON. Answers `201` with a [`RepoInfo`], or an
/// [`ApiErrorBody`]. Relative to [`crate::API_PREFIX`].
pub const REPOS_ROUTE: &str = "/repos";

/// HTML page. `GET` shows the "new repository" form, `POST` takes it as
/// `application/x-www-form-urlencoded` [`CreateRepoRequest`]. Not under the API prefix.
pub const NEW_REPO_PAGE: &str = "/new";

/// Axum route pattern of a user's profile page, which lists their
/// repositories; see [`user_page`] for a concrete path. Usernames that would
/// clash with other top-level pages are reserved at registration.
pub const USER_PAGE_ROUTE: &str = "/{owner}";

/// Path of `username`'s profile page.
pub fn user_page(username: &str) -> String {
    format!("/{username}")
}

/// Axum route pattern of a repository's page; see [`repo_page`] for a concrete path.
pub const REPO_PAGE_ROUTE: &str = "/{owner}/{repo}";

/// Path of a repository's page, where a successful create redirects to.
pub fn repo_page(owner: &str, name: &str) -> String {
    format!("/{owner}/{name}")
}

// ---------------------------------------------------------------------------
// Where bare repositories live on disk
// ---------------------------------------------------------------------------

/// Env var holding the directory under which bare repositories are created.
pub const REPOS_ROOT_ENV: &str = "RIP_REPOS_ROOT";

/// Used when [`REPOS_ROOT_ENV`] is not set, relative to the server's working directory.
pub const DEFAULT_REPOS_ROOT: &str = "target/repos";

/// The repositories root from [`REPOS_ROOT_ENV`] or [`DEFAULT_REPOS_ROOT`].
pub fn repos_root() -> PathBuf {
    env::var_os(REPOS_ROOT_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_REPOS_ROOT))
}

/// Where the bare repository `name` of user `owner` lives: `<root>/<owner>/<name>.git`.
/// Both names must already be valid (see [`validate_repo_name`]); this does not check.
pub fn repo_disk_path(root: &Path, owner: &str, name: &str) -> PathBuf {
    root.join(owner).join(format!("{name}.git"))
}

// ---------------------------------------------------------------------------
// Visibility
// ---------------------------------------------------------------------------

/// Who can see a repository. Stored as `'public'` / `'private'` in `repo.visibility`
/// and written the same way in JSON and in form fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "sqlx", derive(sqlx::Type))]
#[cfg_attr(feature = "sqlx", sqlx(type_name = "TEXT", rename_all = "lowercase"))]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    /// Anyone, logged in or not, can see and clone it.
    #[default]
    Public,
    /// Only the owner can see and clone it.
    Private,
}

impl Visibility {
    pub const ALL: [Visibility; 2] = [Visibility::Public, Visibility::Private];

    pub fn as_str(self) -> &'static str {
        match self {
            Visibility::Public => "public",
            Visibility::Private => "private",
        }
    }
}

impl fmt::Display for Visibility {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Visibility {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        match s {
            "public" => Ok(Visibility::Public),
            "private" => Ok(Visibility::Private),
            _ => Err(()),
        }
    }
}

// ---------------------------------------------------------------------------
// Request
// ---------------------------------------------------------------------------

/// Longest repository name, in characters.
pub const REPO_NAME_MAX: usize = 100;
/// Longest description, in characters.
pub const REPO_DESCRIPTION_MAX: usize = 350;

/// Body of `POST {API_PREFIX}{REPOS_ROUTE}` (JSON) and of `POST {NEW_REPO_PAGE}` (form).
/// The owner is always the logged-in user, never part of the body.
///
/// Missing fields take their defaults, so an empty form still deserializes and
/// is then rejected by [`CreateRepoRequest::validate`] with a message.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CreateRepoRequest {
    pub name: String,
    pub description: String,
    pub visibility: Visibility,
}

impl CreateRepoRequest {
    /// Trims surrounding whitespace from `name` and `description`. Call before
    /// [`validate`](Self::validate), and store the normalized values.
    pub fn normalized(self) -> Self {
        Self {
            name: self.name.trim().to_string(),
            description: self.description.trim().to_string(),
            visibility: self.visibility,
        }
    }

    /// Checks every rule that does not need the database. The first rule broken
    /// is returned. Uniqueness per owner is checked by the database
    /// (index `repo_owner_name_unique`) and reported as [`CreateRepoError::NameTaken`].
    pub fn validate(&self) -> Result<(), CreateRepoError> {
        validate_repo_name(&self.name)?;
        if self.description.chars().count() > REPO_DESCRIPTION_MAX {
            return Err(CreateRepoError::DescriptionTooLong);
        }
        Ok(())
    }
}

/// Repository name rules:
///
/// * 1 to [`REPO_NAME_MAX`] characters;
/// * only ASCII letters, digits, `-`, `_` and `.`;
/// * does not start with `.` (so never `.` or `..`, nor a hidden directory);
/// * does not end with `.git` in any case, since that suffix is added on disk.
///
/// The name is used as given; call it on a trimmed name.
pub fn validate_repo_name(name: &str) -> Result<(), CreateRepoError> {
    if name.is_empty() {
        return Err(CreateRepoError::NameEmpty);
    }
    if name.chars().count() > REPO_NAME_MAX {
        return Err(CreateRepoError::NameTooLong);
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(CreateRepoError::NameInvalidChars);
    }
    if name.starts_with('.') || name.to_ascii_lowercase().ends_with(".git") {
        return Err(CreateRepoError::NameReserved);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Response
// ---------------------------------------------------------------------------

/// A repository as the API returns it. The on-disk path is deliberately left out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoInfo {
    pub id: i64,
    /// Username of the owner.
    pub owner: String,
    pub name: String,
    pub description: String,
    pub visibility: Visibility,
    /// Path of the repository's page, [`repo_page`]`(owner, name)`.
    pub html_path: String,
    pub created_at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Why a create request was refused. Serialized as its snake_case code, for
/// example `"name_taken"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CreateRepoError {
    NameEmpty,
    NameTooLong,
    NameInvalidChars,
    NameReserved,
    DescriptionTooLong,
    /// The owner already has a repository with this name, ignoring case.
    NameTaken,
}

impl CreateRepoError {
    /// The form field the error belongs to: `"name"` or `"description"`.
    pub fn field(self) -> &'static str {
        match self {
            CreateRepoError::DescriptionTooLong => "description",
            _ => "name",
        }
    }

    /// HTTP status: `409 Conflict` for [`NameTaken`](Self::NameTaken), else
    /// `422 Unprocessable Entity`. The form answers with the same status.
    pub fn status(self) -> u16 {
        match self {
            CreateRepoError::NameTaken => 409,
            _ => 422,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            CreateRepoError::NameEmpty => "name_empty",
            CreateRepoError::NameTooLong => "name_too_long",
            CreateRepoError::NameInvalidChars => "name_invalid_chars",
            CreateRepoError::NameReserved => "name_reserved",
            CreateRepoError::DescriptionTooLong => "description_too_long",
            CreateRepoError::NameTaken => "name_taken",
        }
    }
}

impl fmt::Display for CreateRepoError {
    /// A sentence to show next to the field.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CreateRepoError::NameEmpty => f.write_str("Repository name is required."),
            CreateRepoError::NameTooLong => {
                write!(f, "Repository name can be at most {REPO_NAME_MAX} characters.")
            }
            CreateRepoError::NameInvalidChars => f.write_str(
                "Repository name can only contain ASCII letters, digits, '-', '_' and '.'.",
            ),
            CreateRepoError::NameReserved => {
                f.write_str("Repository name cannot start with '.' or end with '.git'.")
            }
            CreateRepoError::DescriptionTooLong => {
                write!(f, "Description can be at most {REPO_DESCRIPTION_MAX} characters.")
            }
            CreateRepoError::NameTaken => f.write_str("You already have a repository with this name."),
        }
    }
}

impl std::error::Error for CreateRepoError {}

/// Error body of every API endpoint: `{"code": "...", "message": "...", "field": "name"}`.
/// `field` is left out when the error is not about one field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiErrorBody {
    /// Machine-readable, such as `name_taken`, `unauthenticated` or `internal`.
    pub code: String,
    /// Human-readable sentence.
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

impl ApiErrorBody {
    /// `401`: no valid session cookie.
    pub fn unauthenticated() -> Self {
        Self {
            code: "unauthenticated".into(),
            message: "You need to sign in.".into(),
            field: None,
        }
    }

    /// `500`: anything else. The details go to the server log, not the client.
    pub fn internal() -> Self {
        Self {
            code: "internal".into(),
            message: "Something went wrong on the server.".into(),
            field: None,
        }
    }
}

impl From<CreateRepoError> for ApiErrorBody {
    fn from(err: CreateRepoError) -> Self {
        Self {
            code: err.code().into(),
            message: err.to_string(),
            field: Some(err.field().into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_names() {
        for name in ["rip_git", "a", "my-repo.rs", "A_1", &"x".repeat(REPO_NAME_MAX)] {
            assert_eq!(validate_repo_name(name), Ok(()), "{name}");
        }
    }

    #[test]
    fn invalid_names() {
        use CreateRepoError::*;
        let cases = [
            ("", NameEmpty),
            (&*"x".repeat(REPO_NAME_MAX + 1), NameTooLong),
            ("has space", NameInvalidChars),
            ("slash/name", NameInvalidChars),
            ("ünïcode", NameInvalidChars),
            (".", NameReserved),
            ("..", NameReserved),
            (".hidden", NameReserved),
            ("repo.git", NameReserved),
            ("repo.GIT", NameReserved),
        ];
        for (name, err) in cases {
            assert_eq!(validate_repo_name(name), Err(err), "{name:?}");
        }
    }

    #[test]
    fn request_is_trimmed_then_validated() {
        let req = CreateRepoRequest {
            name: "  rip_git \n".into(),
            description: " A git host ".into(),
            visibility: Visibility::Private,
        }
        .normalized();
        assert_eq!(req.name, "rip_git");
        assert_eq!(req.description, "A git host");
        assert_eq!(req.validate(), Ok(()));

        let long = CreateRepoRequest {
            name: "ok".into(),
            description: "d".repeat(REPO_DESCRIPTION_MAX + 1),
            ..Default::default()
        };
        assert_eq!(long.validate(), Err(CreateRepoError::DescriptionTooLong));
    }

    #[test]
    fn request_json_defaults_missing_fields() {
        let req: CreateRepoRequest = serde_json::from_str(r#"{"name":"x"}"#).unwrap();
        assert_eq!(req.visibility, Visibility::Public);
        assert_eq!(req.description, "");

        let req: CreateRepoRequest =
            serde_json::from_str(r#"{"name":"x","visibility":"private"}"#).unwrap();
        assert_eq!(req.visibility, Visibility::Private);
    }

    #[test]
    fn error_body_carries_code_field_and_message() {
        let body = ApiErrorBody::from(CreateRepoError::NameTaken);
        let json = serde_json::to_value(&body).unwrap();
        assert_eq!(json["code"], "name_taken");
        assert_eq!(json["field"], "name");
        assert_eq!(CreateRepoError::NameTaken.status(), 409);

        let json = serde_json::to_value(ApiErrorBody::unauthenticated()).unwrap();
        assert!(json.get("field").is_none());
    }

    #[test]
    fn disk_path_and_page_path() {
        assert_eq!(
            repo_disk_path(Path::new("/srv/git"), "dennis", "rip_git"),
            PathBuf::from("/srv/git/dennis/rip_git.git")
        );
        assert_eq!(repo_page("dennis", "rip_git"), "/dennis/rip_git");
    }

    #[test]
    fn visibility_strings_match_serde() {
        for v in Visibility::ALL {
            assert_eq!(serde_json::to_value(v).unwrap(), v.as_str());
            assert_eq!(v.as_str().parse(), Ok(v));
        }
    }
}

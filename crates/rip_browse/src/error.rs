/// Why a browser call failed. The `*NotFound` variants are the ones a web
/// handler answers with `404`; the rest are server errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No repository with that owner and name.
    #[error("repository not found")]
    RepoNotFound,
    /// The revision does not exist or does not lead to a commit.
    #[error("revision not found: {0}")]
    RevNotFound(String),
    /// Nothing at that path in the revision's tree.
    #[error("path not found: {0}")]
    PathNotFound(String),
    /// The path exists but is a file where a directory was expected, or the other way round.
    #[error("wrong kind of entry at {path}: expected a {expected}")]
    WrongKind { path: String, expected: &'static str },
    /// The file is over [`crate::MAX_RAW_SIZE`], too large to serve raw.
    #[error("file too large to serve: {path} ({size} bytes)")]
    TooLarge { path: String, size: u64 },
    #[error(transparent)]
    Git(#[from] gix::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl Error {
    /// Whether this is a "not found" kind of error, a `404` rather than a `500`.
    pub fn is_not_found(&self) -> bool {
        matches!(
            self,
            Error::RepoNotFound | Error::RevNotFound(_) | Error::PathNotFound(_) | Error::WrongKind { .. }
        )
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

//! The plain values the browser hands out.

use std::path::PathBuf;

use chrono::{DateTime, FixedOffset};

/// A repository found on disk by [`crate::Browser::list`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoRef {
    pub owner: String,
    pub name: String,
    pub path: PathBuf,
}

/// Who wrote or committed a commit, and when, in their own time zone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub name: String,
    pub email: String,
    pub time: DateTime<FixedOffset>,
}

/// One line of a commit log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitSummary {
    /// Full hex hash.
    pub id: String,
    /// Abbreviated hash, unique in the repository (at least 7 characters).
    pub short_id: String,
    /// First line of the message.
    pub summary: String,
    pub author: Signature,
}

/// Everything about one commit, for its own page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitDetail {
    pub id: String,
    pub short_id: String,
    pub summary: String,
    /// The message after the summary line, trimmed; empty when there is none.
    pub body: String,
    pub author: Signature,
    pub committer: Signature,
    /// Full hex hashes of the parents, first parent first.
    pub parents: Vec<String>,
    /// Full hex hash of the root tree.
    pub tree: String,
}

/// A branch and the commit at its tip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    /// Short name, such as `main` or `feature/x`.
    pub name: String,
    /// Full ref name, such as `refs/heads/main`. Use this as the `rev` in links:
    /// unlike the short name it cannot be confused with a tag.
    pub full_name: String,
    /// Whether `HEAD` points at this branch.
    pub is_head: bool,
    pub commit: CommitSummary,
}

/// A tag and the commit it leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// Short name, such as `v1.0`.
    pub name: String,
    /// Full ref name, such as `refs/tags/v1.0`. Use this as the `rev` in links:
    /// a branch of the same name would win over the short name.
    pub full_name: String,
    /// The tag message for an annotated tag; `None` for a lightweight one.
    pub message: Option<String>,
    pub commit: CommitSummary,
}

/// Names of branches or tags, most recently committed first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefNames {
    /// Short names, at most as many as were asked for.
    pub names: Vec<String>,
    /// The one of `names` that `HEAD` points at; always `None` for tags.
    pub head: Option<String>,
    /// How many there are in the repository.
    pub total: usize,
}

/// What a tree entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryKind {
    Dir,
    File,
    /// A file with the executable bit.
    Executable,
    Symlink,
    /// A git submodule; its id is a commit in another repository.
    Submodule,
}

impl EntryKind {
    pub fn is_dir(self) -> bool {
        self == EntryKind::Dir
    }

    /// Files, executables and symlinks: entries whose content [`crate::Repo::file`] can show.
    pub fn is_blob(self) -> bool {
        matches!(self, EntryKind::File | EntryKind::Executable | EntryKind::Symlink)
    }
}

/// One entry of a directory listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    /// File or directory name, without any `/`.
    pub name: String,
    /// Path from the repository root, `/`-separated, for display. Names that
    /// are not UTF-8 are shown lossily here; link with [`path_bytes`](Self::path_bytes).
    pub path: String,
    /// The exact path bytes, to percent-encode into links and pass back to
    /// [`crate::Repo::tree`], [`crate::Repo::file`] and the rest.
    pub path_bytes: Vec<u8>,
    pub kind: EntryKind,
    /// Hex hash of the blob, tree or (for a submodule) commit.
    pub id: String,
    /// Size in bytes, for blobs only.
    pub size: Option<u64>,
}

/// A file's content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileContent {
    /// Valid UTF-8 without NUL bytes.
    Text(String),
    /// Anything else; only its size is worth showing.
    Binary,
    /// Over [`crate::MAX_FILE_SIZE`], so not loaded. [`crate::Repo::raw`] still returns it.
    TooLarge,
}

/// A file at a revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub name: String,
    /// For display; see [`TreeEntry::path`].
    pub path: String,
    /// The exact path bytes; see [`TreeEntry::path_bytes`].
    pub path_bytes: Vec<u8>,
    pub kind: EntryKind,
    /// Hex hash of the blob.
    pub id: String,
    pub size: u64,
    pub content: FileContent,
}

impl File {
    pub fn text(&self) -> Option<&str> {
        match &self.content {
            FileContent::Text(text) => Some(text),
            FileContent::Binary | FileContent::TooLarge => None,
        }
    }
}

/// One page of a commit log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogPage {
    pub commits: Vec<CommitSummary>,
    /// Whether there are more commits after this page.
    pub has_more: bool,
    /// Whether the walk stopped at [`crate::MAX_LOG_WALK`] commits before
    /// it could fill the page or reach the end. `has_more` is then set too,
    /// but later pages may well be cut short the same way; say "history is
    /// too long to search further" rather than offering endless pages.
    pub truncated: bool,
}

/// What [`crate::Repo::split_rev_path`] found at the start of a URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RefKind {
    Branch,
    Tag,
    /// A full commit hash: a detached view.
    Commit,
}

/// A URL's `{ref}/{path}`, split by [`crate::Repo::split_rev_path`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevPath {
    /// The name as written in the URL, such as `feature/login`, or the hash.
    pub name: String,
    /// What to pass as `rev` to the other calls: the full ref name, such as
    /// `refs/heads/feature/login`, or the hash.
    pub rev: String,
    pub kind: RefKind,
    /// Full hash of the commit it leads to.
    pub commit: String,
    /// The rest of the URL, without leading or trailing `/`; `""` for the root.
    pub path: Vec<u8>,
}

/// The README of a directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Readme {
    /// The file it was read from, such as `README.md`.
    pub file: File,
    /// Whether it is Markdown (`.md` / `.markdown`), to render rather than show as plain text.
    pub is_markdown: bool,
}

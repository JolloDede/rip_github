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
    /// Whether `HEAD` points at this branch.
    pub is_head: bool,
    pub commit: CommitSummary,
}

/// A tag and the commit it leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// Short name, such as `v1.0`.
    pub name: String,
    /// The tag message for an annotated tag; `None` for a lightweight one.
    pub message: Option<String>,
    pub commit: CommitSummary,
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
    /// Path from the repository root, `/`-separated.
    pub path: String,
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
    pub path: String,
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
}

/// The README of a directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Readme {
    /// The file it was read from, such as `README.md`.
    pub file: File,
    /// Whether it is Markdown (`.md` / `.markdown`), to render rather than show as plain text.
    pub is_markdown: bool,
}

//! [`Repo`]: one opened repository and every read the browser does on it.

use std::path::{Path, PathBuf};

use chrono::{DateTime, FixedOffset, TimeZone, Utc};
use gix::{
    ObjectId,
    bstr::ByteSlice,
    object::Kind,
    revision::walk::Sorting,
    traverse::commit::simple::CommitTimeOrder,
};

use crate::{
    Branch, CommitDetail, CommitSummary, EntryKind, Error, File, FileContent, LogPage, Readme,
    Result, Signature, Tag, TreeEntry,
};

/// Files larger than this are not loaded by [`Repo::file`]; their content is
/// [`FileContent::TooLarge`]. [`Repo::raw`] still returns them.
pub const MAX_FILE_SIZE: u64 = 1024 * 1024;

/// README file names, best first, compared without case. Any other
/// `README.*` comes after these.
const README_NAMES: [&str; 5] = ["readme.md", "readme.markdown", "readme", "readme.txt", "readme.rst"];

/// An opened repository. Cheap to open, so a web handler can open one per request.
pub struct Repo {
    repo: gix::Repository,
}

impl Repo {
    /// Opens the repository at `path`, bare or not.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        Ok(Self { repo: gix::open(path)? })
    }

    /// The git directory, for a bare repository the repository itself.
    pub fn path(&self) -> &Path {
        self.repo.path()
    }

    /// The `description` file, unless it is missing, empty, or git's placeholder text.
    pub fn description(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.repo.path().join("description")).ok()?;
        let text = text.trim();
        (!text.is_empty() && !text.starts_with("Unnamed repository;")).then(|| text.to_owned())
    }

    /// The branch `HEAD` points at, such as `main`, even if it has no commits
    /// yet. `None` when `HEAD` is detached.
    pub fn head_branch(&self) -> Result<Option<String>> {
        Ok(self.repo.head_name()?.map(|name| name.shorten().to_string()))
    }

    /// Whether the repository has no commits at all (a freshly created one).
    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.repo.head()?.is_unborn() && self.repo.references()?.all()?.next().is_none())
    }

    /// The revision to show when none is given: `HEAD`'s branch if it has
    /// commits, else the first other branch, else (detached `HEAD`) `HEAD`.
    /// `None` for an empty repository.
    pub fn default_rev(&self) -> Result<Option<String>> {
        let head = self.repo.head()?;
        if !head.is_unborn() {
            return Ok(Some(match head.referent_name() {
                Some(name) => name.shorten().to_string(),
                None => "HEAD".to_owned(),
            }));
        }
        let first = self.repo.references()?.local_branches()?.next().transpose()?;
        Ok(first.map(|branch| branch.name().shorten().to_string()))
    }

    /// Every local branch with its tip commit, most recently committed first.
    pub fn branches(&self) -> Result<Vec<Branch>> {
        let head = self.head_branch()?;
        let mut branches = Vec::new();
        for reference in self.repo.references()?.local_branches()? {
            let mut reference = reference?;
            let name = reference.name().shorten().to_string();
            let commit = reference.peel_to_commit()?;
            branches.push((
                commit.time()?.seconds,
                Branch {
                    is_head: head.as_deref() == Some(name.as_str()),
                    name,
                    commit: self.summarize(&commit)?,
                },
            ));
        }
        branches.sort_by(|(a_time, a), (b_time, b)| b_time.cmp(a_time).then_with(|| a.name.cmp(&b.name)));
        Ok(branches.into_iter().map(|(_, branch)| branch).collect())
    }

    /// Every tag that leads to a commit, most recent commit first. Tags of
    /// trees or blobs are left out.
    pub fn tags(&self) -> Result<Vec<Tag>> {
        let mut tags = Vec::new();
        for reference in self.repo.references()?.tags()? {
            let reference = reference?;
            let name = reference.name().shorten().to_string();
            let object = reference.id().object()?;
            let message = match object.kind {
                Kind::Tag => {
                    let tag = object.clone().into_tag();
                    let message = tag.decode()?.message.to_str_lossy().trim().to_owned();
                    Some(message)
                }
                _ => None,
            };
            let Ok(commit) = object.peel_to_kind(Kind::Commit) else {
                continue;
            };
            let commit = commit.into_commit();
            tags.push((commit.time()?.seconds, Tag { name, message, commit: self.summarize(&commit)? }));
        }
        tags.sort_by(|(a_time, a), (b_time, b)| b_time.cmp(a_time).then_with(|| a.name.cmp(&b.name)));
        Ok(tags.into_iter().map(|(_, tag)| tag).collect())
    }

    /// The entries of directory `path` at `rev`: directories first, then by
    /// name ignoring case. `""` is the root.
    pub fn tree(&self, rev: &str, path: &str) -> Result<Vec<TreeEntry>> {
        let path = normalize_path(path)?;
        let root = self.root_tree(rev)?;
        let tree = if path.is_empty() {
            root
        } else {
            let entry = root
                .lookup_entry_by_path(&path)?
                .ok_or_else(|| Error::PathNotFound(path.clone()))?;
            if !entry.mode().is_tree() {
                return Err(Error::WrongKind { path, expected: "directory" });
            }
            entry.object()?.into_tree()
        };

        let mut entries = Vec::new();
        for entry in tree.iter() {
            let entry = entry?;
            let kind = entry_kind(entry.mode());
            let name = entry.filename().to_str_lossy().into_owned();
            let size = if kind.is_blob() {
                Some(self.repo.find_header(entry.object_id())?.size())
            } else {
                None
            };
            entries.push(TreeEntry {
                path: join(&path, &name),
                name,
                kind,
                id: entry.object_id().to_string(),
                size,
            });
        }
        entries.sort_by(|a, b| {
            b.kind
                .is_dir()
                .cmp(&a.kind.is_dir())
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(entries)
    }

    /// The file at `path` in `rev`. Text is returned as a string; binary
    /// content and files over [`MAX_FILE_SIZE`] are only described.
    pub fn file(&self, rev: &str, path: &str) -> Result<File> {
        let root = self.root_tree(rev)?;
        self.file_in(&root, &normalize_path(path)?)
    }

    /// The raw bytes of the file at `path` in `rev`, whatever its size or
    /// content, for a "raw" or download link.
    pub fn raw(&self, rev: &str, path: &str) -> Result<Vec<u8>> {
        let path = normalize_path(path)?;
        let root = self.root_tree(rev)?;
        let entry = self.blob_entry(&root, &path)?;
        Ok(entry.object()?.detach().data)
    }

    /// The README of directory `dir` (`""` for the root) at `rev`, if it has one.
    pub fn readme(&self, rev: &str, dir: &str) -> Result<Option<Readme>> {
        let dir = normalize_path(dir)?;
        let entries = self.tree(rev, &dir)?;
        let rank = |name: &str| {
            let lower = name.to_lowercase();
            README_NAMES
                .iter()
                .position(|candidate| *candidate == lower)
                .or_else(|| lower.starts_with("readme.").then_some(README_NAMES.len()))
        };
        let Some(entry) = entries
            .iter()
            .filter(|entry| entry.kind.is_blob())
            .filter_map(|entry| rank(&entry.name).map(|rank| (rank, entry)))
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, entry)| entry)
        else {
            return Ok(None);
        };
        let file = self.file_in(&self.root_tree(rev)?, &entry.path)?;
        let lower = file.name.to_lowercase();
        let is_markdown = lower.ends_with(".md") || lower.ends_with(".markdown");
        Ok(Some(Readme { file, is_markdown }))
    }

    /// Up to `limit` commits reachable from `rev`, newest first, after
    /// skipping `skip`. With a non-empty `path`, only commits that changed
    /// something at or under it (like `git log -- <path>`; a merge that
    /// matches any of its parents there is left out).
    pub fn log(&self, rev: &str, path: &str, skip: usize, limit: usize) -> Result<LogPage> {
        let path = normalize_path(path)?;
        let start = self.find_commit(rev)?.id;
        let walk = self
            .repo
            .rev_walk([start])
            .sorting(Sorting::ByCommitTime(CommitTimeOrder::NewestFirst))
            .all()?;

        let mut commits = Vec::new();
        let mut skipped = 0;
        let mut has_more = false;
        for info in walk {
            let info = info?;
            let commit = info.object()?;
            if !path.is_empty() && !self.touches(&commit, &path)? {
                continue;
            }
            if skipped < skip {
                skipped += 1;
                continue;
            }
            if commits.len() == limit {
                has_more = true;
                break;
            }
            commits.push(self.summarize(&commit)?);
        }
        Ok(LogPage { commits, has_more })
    }

    /// One commit in full.
    pub fn commit(&self, rev: &str) -> Result<CommitDetail> {
        let commit = self.find_commit(rev)?;
        let message = commit.message()?;
        let body = message.body.map(|body| body.to_str_lossy().trim().to_owned()).unwrap_or_default();
        Ok(CommitDetail {
            id: commit.id.to_string(),
            short_id: commit.id().shorten_or_id().to_string(),
            summary: message.summary().to_str_lossy().into_owned(),
            body,
            author: signature(commit.author()?)?,
            committer: signature(commit.committer()?)?,
            parents: commit.parent_ids().map(|id| id.to_string()).collect(),
            tree: commit.tree_id()?.to_string(),
        })
    }

    /// The full hash of the commit `rev` leads to.
    pub fn commit_id(&self, rev: &str) -> Result<String> {
        Ok(self.find_commit(rev)?.id.to_string())
    }

    // -----------------------------------------------------------------------

    fn find_commit(&self, rev: &str) -> Result<gix::Commit<'_>> {
        let not_found = || Error::RevNotFound(rev.to_owned());
        // A leading `-` is never a revision; refuse it like git would refuse an option.
        if rev.is_empty() || rev.starts_with('-') {
            return Err(not_found());
        }
        let id = self.repo.rev_parse_single(rev).map_err(|_| not_found())?;
        let object = id.object()?;
        object.peel_to_commit().map_err(|_| not_found())
    }

    fn root_tree(&self, rev: &str) -> Result<gix::Tree<'_>> {
        Ok(self.find_commit(rev)?.tree()?)
    }

    fn file_in(&self, root: &gix::Tree<'_>, path: &str) -> Result<File> {
        let entry = self.blob_entry(root, path)?;
        let kind = entry_kind(entry.mode());
        let id = entry.object_id();
        let size = self.repo.find_header(id)?.size();
        let content = if size > MAX_FILE_SIZE {
            FileContent::TooLarge
        } else {
            classify(entry.object()?.detach().data)
        };
        Ok(File {
            name: path.rsplit('/').next().unwrap_or(path).to_owned(),
            path: path.to_owned(),
            kind,
            id: id.to_string(),
            size,
            content,
        })
    }

    fn blob_entry<'r>(&'r self, root: &gix::Tree<'r>, path: &str) -> Result<gix::object::tree::Entry<'r>> {
        if path.is_empty() {
            return Err(Error::WrongKind { path: String::new(), expected: "file" });
        }
        let entry = root
            .lookup_entry_by_path(path)?
            .ok_or_else(|| Error::PathNotFound(path.to_owned()))?;
        if !entry_kind(entry.mode()).is_blob() {
            return Err(Error::WrongKind { path: path.to_owned(), expected: "file" });
        }
        Ok(entry)
    }

    /// Whether `commit` changed anything at `path` compared to its parents.
    fn touches(&self, commit: &gix::Commit<'_>, path: &str) -> Result<bool> {
        let mine = self.id_at(commit, path)?;
        let mut parents = commit.parent_ids().peekable();
        if parents.peek().is_none() {
            return Ok(mine.is_some());
        }
        for parent in parents {
            let parent = parent.object()?.into_commit();
            if self.id_at(&parent, path)? == mine {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn id_at(&self, commit: &gix::Commit<'_>, path: &str) -> Result<Option<ObjectId>> {
        Ok(commit.tree()?.lookup_entry_by_path(path)?.map(|entry| entry.object_id()))
    }

    fn summarize(&self, commit: &gix::Commit<'_>) -> Result<CommitSummary> {
        Ok(CommitSummary {
            id: commit.id.to_string(),
            short_id: commit.id().shorten_or_id().to_string(),
            summary: commit.message()?.summary().to_str_lossy().into_owned(),
            author: signature(commit.author()?)?,
        })
    }
}

fn signature(sig: gix::actor::SignatureRef<'_>) -> Result<Signature> {
    let time = sig.time()?;
    let offset = FixedOffset::east_opt(time.offset).unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
    let utc = DateTime::<Utc>::from_timestamp(time.seconds, 0).unwrap_or_default();
    Ok(Signature {
        name: sig.name.to_str_lossy().into_owned(),
        email: sig.email.to_str_lossy().into_owned(),
        time: offset.from_utc_datetime(&utc.naive_utc()),
    })
}

fn entry_kind(mode: gix::object::tree::EntryMode) -> EntryKind {
    use gix::object::tree::EntryKind as Git;
    match mode.kind() {
        Git::Tree => EntryKind::Dir,
        Git::Blob => EntryKind::File,
        Git::BlobExecutable => EntryKind::Executable,
        Git::Link => EntryKind::Symlink,
        Git::Commit => EntryKind::Submodule,
    }
}

/// Text when it is UTF-8 without NUL bytes, otherwise binary.
fn classify(data: Vec<u8>) -> FileContent {
    if data.contains(&0) {
        return FileContent::Binary;
    }
    match String::from_utf8(data) {
        Ok(text) => FileContent::Text(text),
        Err(_) => FileContent::Binary,
    }
}

/// `a//b/` → `a/b`. Refuses `.` and `..` components, so a path from a URL
/// can only name something inside the tree.
fn normalize_path(path: &str) -> Result<String> {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.iter().any(|part| *part == "." || *part == "..") {
        return Err(Error::PathNotFound(path.to_owned()));
    }
    Ok(parts.join("/"))
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_normalized() {
        assert_eq!(normalize_path("").unwrap(), "");
        assert_eq!(normalize_path("/").unwrap(), "");
        assert_eq!(normalize_path("/src//lib.rs/").unwrap(), "src/lib.rs");
        assert!(normalize_path("../etc/passwd").is_err());
        assert!(normalize_path("src/./lib.rs").is_err());
    }

    #[test]
    fn content_is_classified() {
        assert_eq!(classify(b"hello\n".to_vec()), FileContent::Text("hello\n".into()));
        assert_eq!(classify(vec![b'a', 0, b'b']), FileContent::Binary);
        assert_eq!(classify(vec![0xff, 0xfe]), FileContent::Binary);
    }
}

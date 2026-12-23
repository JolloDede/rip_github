//! [`Repo`]: one opened repository and every read the browser does on it.

use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, HashSet},
    path::{Path, PathBuf},
};

use chrono::{DateTime, FixedOffset, TimeZone, Utc};
use gix::{
    ObjectId,
    bstr::{BStr, ByteSlice},
    object::{Kind, tree::EntryMode},
};

use crate::{
    Branch, CommitDetail, CommitSummary, EntryKind, Error, File, FileContent, LogPage, Readme,
    RefKind, RefNames, Result, RevPath, Signature, Tag, TreeEntry,
};

/// Files larger than this are not loaded by [`Repo::file`]; their content is
/// [`FileContent::TooLarge`]. [`Repo::raw`] still returns them, up to [`MAX_RAW_SIZE`].
pub const MAX_FILE_SIZE: u64 = 1024 * 1024;

/// Files larger than this are refused by [`Repo::raw`] with [`Error::TooLarge`],
/// because the whole blob has to be held in memory to serve it.
pub const MAX_RAW_SIZE: u64 = 64 * 1024 * 1024;

/// The most commits one [`Repo::log`] page returns; a larger `limit` is clamped to it.
pub const MAX_LOG_LIMIT: usize = 100;

/// The most commits one [`Repo::log`] call looks at, skipped ones included.
/// When it runs out the page is cut short and [`LogPage::truncated`] is set,
/// so a deep page or a rarely changed path cannot walk all of a huge history.
pub const MAX_LOG_WALK: usize = 20_000;

/// Memory for decoded objects, per opened repository.
const OBJECT_CACHE_SIZE: usize = 8 * 1024 * 1024;

/// The most parent steps the `~N` / `^N` suffixes of one revision may take.
const MAX_ANCESTRY: u64 = 100_000;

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
        let mut repo = gix::open(path)?;
        // History walks read the same commits and trees over and over.
        repo.object_cache_size_if_unset(OBJECT_CACHE_SIZE);
        Ok(Self { repo })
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
    /// A branch whose tip cannot be read (dangling, or not a commit) is left
    /// out rather than failing the whole list.
    pub fn branches(&self) -> Result<Vec<Branch>> {
        let head = self.head_branch()?;
        let mut branches = Vec::new();
        for reference in self.repo.references()?.local_branches()? {
            let Ok(mut reference) = reference else { continue };
            let name = reference.name().shorten().to_string();
            let full_name = reference.name().as_bstr().to_str_lossy().into_owned();
            let Ok(commit) = reference.peel_to_commit() else { continue };
            let Ok(summary) = self.summarize(&commit) else { continue };
            branches.push((
                commit_seconds(&commit),
                Branch { is_head: head.as_deref() == Some(name.as_str()), name, full_name, commit: summary },
            ));
        }
        branches.sort_by(|(a_time, a), (b_time, b)| b_time.cmp(a_time).then_with(|| a.name.cmp(&b.name)));
        Ok(branches.into_iter().map(|(_, branch)| branch).collect())
    }

    /// Every tag that leads to a commit, most recent commit first. Tags of
    /// trees or blobs, and tags that cannot be read, are left out.
    pub fn tags(&self) -> Result<Vec<Tag>> {
        let mut tags = Vec::new();
        for reference in self.repo.references()?.tags()? {
            let Ok(reference) = reference else { continue };
            let name = reference.name().shorten().to_string();
            let full_name = reference.name().as_bstr().to_str_lossy().into_owned();
            let Ok(object) = reference.id().object() else { continue };
            let message = match object.kind {
                Kind::Tag => {
                    let tag = object.clone().into_tag();
                    tag.decode().ok().map(|tag| tag.message.to_str_lossy().trim().to_owned())
                }
                _ => None,
            };
            let Ok(commit) = object.peel_to_kind(Kind::Commit) else { continue };
            let commit = commit.into_commit();
            let Ok(summary) = self.summarize(&commit) else { continue };
            tags.push((commit_seconds(&commit), Tag { name, full_name, message, commit: summary }));
        }
        tags.sort_by(|(a_time, a), (b_time, b)| b_time.cmp(a_time).then_with(|| a.name.cmp(&b.name)));
        Ok(tags.into_iter().map(|(_, tag)| tag).collect())
    }

    /// The names of the `limit` most recently committed branches, `HEAD`'s
    /// always among them. Much cheaper than [`branches`](Self::branches).
    pub fn branch_names(&self, limit: usize) -> Result<RefNames> {
        let head = self.head_branch()?;
        self.newest_names(self.repo.references()?.local_branches()?, head, limit)
    }

    /// The names of the `limit` tags whose commits are most recent. Much
    /// cheaper than [`tags`](Self::tags).
    pub fn tag_names(&self, limit: usize) -> Result<RefNames> {
        self.newest_names(self.repo.references()?.tags()?, None, limit)
    }

    /// Leaves out refs that do not lead to a readable commit, like `branches` and `tags`.
    fn newest_names<'r, E>(
        &'r self,
        refs: impl Iterator<Item = std::result::Result<gix::Reference<'r>, E>>,
        head: Option<String>,
        limit: usize,
    ) -> Result<RefNames> {
        let mut found: Vec<(bool, i64, String)> = Vec::new();
        for reference in refs {
            let Ok(mut reference) = reference else { continue };
            let name = reference.name().shorten().to_string();
            let Ok(commit) = reference.peel_to_commit() else { continue };
            found.push((head.as_deref() == Some(name.as_str()), commit_seconds(&commit), name));
        }
        let total = found.len();
        // HEAD's branch has to survive the cut.
        found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then_with(|| a.2.cmp(&b.2)));
        found.truncate(limit);
        found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.2.cmp(&b.2)));
        Ok(RefNames {
            head: found.iter().find(|(is_head, ..)| *is_head).map(|(.., name)| name.clone()),
            names: found.into_iter().map(|(.., name)| name).collect(),
            total,
        })
    }

    /// The entries of directory `path` at `rev`: directories first, then by
    /// name ignoring case. `""` is the root.
    ///
    /// Paths are bytes so that names which are not UTF-8 can be reached: pass
    /// a `&str`, or a [`TreeEntry::path_bytes`] as it was handed out.
    pub fn tree(&self, rev: &str, path: impl AsRef<[u8]>) -> Result<Vec<TreeEntry>> {
        let path = normalize_path(path.as_ref())?;
        let root = self.root_tree(rev)?;
        self.tree_in(&root, &path)
    }

    /// The file at `path` in `rev`. Text is returned as a string; binary
    /// content and files over [`MAX_FILE_SIZE`] are only described.
    pub fn file(&self, rev: &str, path: impl AsRef<[u8]>) -> Result<File> {
        let path = normalize_path(path.as_ref())?;
        let root = self.root_tree(rev)?;
        self.file_in(&root, &path)
    }

    /// The raw bytes of the file at `path` in `rev`, whatever its content,
    /// for a "raw" or download link. Files over [`MAX_RAW_SIZE`] are refused
    /// with [`Error::TooLarge`] before anything is loaded.
    pub fn raw(&self, rev: &str, path: impl AsRef<[u8]>) -> Result<Vec<u8>> {
        let path = normalize_path(path.as_ref())?;
        let root = self.root_tree(rev)?;
        let entry = self.blob_entry(&root, &path)?;
        let size = self.repo.find_header(entry.object_id())?.size();
        if size > MAX_RAW_SIZE {
            return Err(Error::TooLarge { path: lossy(&path), size });
        }
        Ok(entry.object()?.detach().data)
    }

    /// The README of directory `dir` (`""` for the root) at `rev`, if it has
    /// one. A symlinked README is skipped, since its content is only the
    /// link target.
    pub fn readme(&self, rev: &str, dir: impl AsRef<[u8]>) -> Result<Option<Readme>> {
        let dir = normalize_path(dir.as_ref())?;
        let root = self.root_tree(rev)?;
        let entries = self.tree_in(&root, &dir)?;
        let rank = |name: &str| {
            let lower = name.to_lowercase();
            README_NAMES
                .iter()
                .position(|candidate| *candidate == lower)
                .or_else(|| lower.starts_with("readme.").then_some(README_NAMES.len()))
        };
        let Some(entry) = entries
            .iter()
            .filter(|entry| matches!(entry.kind, EntryKind::File | EntryKind::Executable))
            .filter_map(|entry| rank(&entry.name).map(|rank| (rank, entry)))
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, entry)| entry)
        else {
            return Ok(None);
        };
        let file = self.file_in(&root, &entry.path_bytes)?;
        let lower = file.name.to_lowercase();
        let is_markdown = lower.ends_with(".md") || lower.ends_with(".markdown");
        Ok(Some(Readme { file, is_markdown }))
    }

    /// Up to `limit` (at most [`MAX_LOG_LIMIT`]) commits reachable from
    /// `rev`, newest first by committer time, after skipping `skip`.
    ///
    /// With a non-empty `path`, only commits that changed something at or
    /// under it, content or file mode, simplified like `git log -- <path>`:
    /// a merge that leaves the path as one of its parents had it is not
    /// shown, and only that parent's history is followed, so side branches
    /// whose changes there were thrown away do not show up.
    ///
    /// At most [`MAX_LOG_WALK`] commits are looked at per call; see
    /// [`LogPage::truncated`].
    pub fn log(&self, rev: &str, path: impl AsRef<[u8]>, skip: usize, limit: usize) -> Result<LogPage> {
        let path = normalize_path(path.as_ref())?;
        let limit = limit.min(MAX_LOG_LIMIT);
        let start = self.find_commit(rev)?;

        // Newest first; equal times in the order they were queued.
        let mut queue = BinaryHeap::new();
        let mut seen = HashSet::new();
        let mut order = 0u64;
        let mut push = |queue: &mut BinaryHeap<(i64, Reverse<u64>, ObjectId)>, commit: &gix::Commit<'_>| {
            if seen.insert(commit.id) {
                order += 1;
                queue.push((commit_seconds(commit), Reverse(order), commit.id));
            }
        };
        push(&mut queue, &start);

        let mut page = LogPage { commits: Vec::new(), has_more: false, truncated: false };
        // What is at `path` in commits already looked at as someone's parent.
        let mut known = HashMap::new();
        let mut skipped = 0;
        let mut walked = 0;
        while let Some((_, _, id)) = queue.pop() {
            if walked == MAX_LOG_WALK {
                page.has_more = true;
                page.truncated = true;
                break;
            }
            walked += 1;
            let commit = self.repo.find_commit(id)?;
            let parents = commit
                .parent_ids()
                .map(|parent| Ok(self.repo.find_commit(parent)?))
                .collect::<Result<Vec<_>>>()?;

            let show = if path.is_empty() {
                parents.iter().for_each(|parent| push(&mut queue, parent));
                true
            } else {
                let mine = match known.remove(&commit.id) {
                    Some(entry) => entry,
                    None => self.entry_at(&commit, &path)?,
                };
                let mut same = None;
                for parent in &parents {
                    let theirs = self.entry_at(parent, &path)?;
                    known.insert(parent.id, theirs);
                    if theirs == mine {
                        same = Some(parent);
                        break;
                    }
                }
                match same {
                    // Unchanged against this parent: hide it and follow only that parent.
                    Some(parent) => {
                        push(&mut queue, parent);
                        false
                    }
                    None => {
                        parents.iter().for_each(|parent| push(&mut queue, parent));
                        // A root commit "changes" the path if it creates it.
                        !parents.is_empty() || mine.is_some()
                    }
                }
            };
            if !show {
                continue;
            }
            if skipped < skip {
                skipped += 1;
                continue;
            }
            if page.commits.len() == limit {
                page.has_more = true;
                break;
            }
            page.commits.push(self.summarize(&commit)?);
        }
        Ok(page)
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
            author: signature(commit.author()?),
            committer: signature(commit.committer()?),
            parents: commit.parent_ids().map(|id| id.to_string()).collect(),
            tree: commit.tree_id()?.to_string(),
        })
    }

    /// The full hash of the commit `rev` leads to.
    pub fn commit_id(&self, rev: &str) -> Result<String> {
        Ok(self.find_commit(rev)?.id.to_string())
    }

    /// Splits the `{ref}/{path}` part of a URL such as `/tree/feature/login/src/lib.rs`,
    /// where the ref name may itself contain `/`.
    ///
    /// The longest branch or tag name that `rest` starts with wins, ending at
    /// a `/` or at the end; a branch wins over a tag of the same name, like
    /// [`Repo::tree`] and the rest resolve it. Failing that, `rest` may start
    /// with a full 40-digit commit hash. Abbreviated hashes and `~`/`^`
    /// suffixes are not accepted, so URLs stay unambiguous.
    ///
    /// Each candidate is looked up directly (one ref lookup per `/` in the
    /// name part), without listing branches or tags. `rest` is the decoded
    /// URL bytes; leading and trailing `/` are ignored. `None` when nothing fits.
    pub fn split_rev_path(&self, rest: impl AsRef<[u8]>) -> Result<Option<RevPath>> {
        let rest = trim_slashes(rest.as_ref());
        if rest.is_empty() {
            return Ok(None);
        }
        // Where a ref name may end: before each `/`, and at the end. Longest first.
        let mut ends: Vec<usize> = rest.iter().enumerate().filter(|(_, b)| **b == b'/').map(|(i, _)| i).collect();
        ends.push(rest.len());
        for &end in ends.iter().rev() {
            let Ok(name) = std::str::from_utf8(&rest[..end]) else { continue };
            for (kind, prefix) in [(RefKind::Branch, "refs/heads/"), (RefKind::Tag, "refs/tags/")] {
                let full_name = format!("{prefix}{name}");
                if gix::refs::FullName::try_from(full_name.as_str()).is_err() {
                    continue;
                }
                let Some(mut reference) = self.repo.try_find_reference(full_name.as_str())? else { continue };
                // A ref that does not lead to a commit cannot be browsed; try a shorter name.
                let Some(commit) = reference.peel_to_id().ok().and_then(|id| self.peel_commit(id.detach())) else {
                    continue;
                };
                return Ok(Some(RevPath {
                    name: name.to_owned(),
                    rev: full_name,
                    kind,
                    commit: commit.id.to_string(),
                    path: trim_slashes(&rest[end..]).to_vec(),
                }));
            }
        }

        let (hash, after) = rest.split_at(rest.len().min(40));
        let is_hash = hash.len() == 40 && hash.iter().all(u8::is_ascii_hexdigit);
        if !is_hash || !(after.is_empty() || after[0] == b'/') {
            return Ok(None);
        }
        let hash = std::str::from_utf8(hash).expect("hex digits are ASCII");
        let Some(commit) = self.resolve_base(hash)?.and_then(|id| self.peel_commit(id)) else {
            return Ok(None);
        };
        Ok(Some(RevPath {
            name: hash.to_owned(),
            rev: hash.to_owned(),
            kind: RefKind::Commit,
            commit: commit.id.to_string(),
            path: trim_slashes(after).to_vec(),
        }))
    }

    // -----------------------------------------------------------------------

    /// Resolves `rev` (see the crate docs for what is accepted) to a commit.
    fn find_commit(&self, rev: &str) -> Result<gix::Commit<'_>> {
        let not_found = || Error::RevNotFound(rev.to_owned());
        // Ref names cannot contain `~` or `^`, so the first one starts the suffixes.
        let (base, mut suffix) = rev.split_at(rev.find(['~', '^']).unwrap_or(rev.len()));
        let id = self.resolve_base(base)?.ok_or_else(not_found)?;
        let mut commit = self.peel_commit(id).ok_or_else(not_found)?;

        let mut steps = 0u64;
        while let Some(op) = suffix.chars().next() {
            let rest = &suffix[op.len_utf8()..];
            let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            let count: u64 = match &rest[..digits] {
                "" => 1,
                n => n.parse().map_err(|_| not_found())?,
            };
            suffix = &rest[digits..];
            // `~N`: N first parents back. `^N`: the Nth parent. `^0`: the commit itself.
            let (nth, times) = match op {
                '~' => (0, count),
                '^' if count == 0 => continue,
                '^' => (usize::try_from(count - 1).map_err(|_| not_found())?, 1),
                _ => return Err(not_found()),
            };
            steps = steps.saturating_add(times);
            if steps > MAX_ANCESTRY {
                return Err(not_found());
            }
            for _ in 0..times {
                let parent = commit.parent_ids().nth(nth).ok_or_else(not_found)?.detach();
                commit = self.peel_commit(parent).ok_or_else(not_found)?;
            }
        }
        Ok(commit)
    }

    /// What a revision without `~`/`^` suffixes names: `HEAD`, a full
    /// `refs/heads/...` or `refs/tags/...` name, a branch, a tag (a branch
    /// wins over a tag of the same name), or a hex hash of 4 to 40 digits.
    /// Nothing else, so no `:/text` searches, `@{...}` lookups or ranges.
    fn resolve_base(&self, base: &str) -> Result<Option<ObjectId>> {
        if base.is_empty() || base.starts_with('-') {
            return Ok(None);
        }
        let candidates = if base == "HEAD" || base.starts_with("refs/heads/") || base.starts_with("refs/tags/") {
            vec![base.to_owned()]
        } else {
            vec![format!("refs/heads/{base}"), format!("refs/tags/{base}")]
        };
        for name in candidates {
            // Refuses `..`, `@{`, `:` and the rest of what git does not allow in a ref name.
            if name != "HEAD" && gix::refs::FullName::try_from(name.as_str()).is_err() {
                continue;
            }
            if let Some(mut reference) = self.repo.try_find_reference(name.as_str())? {
                // An unborn HEAD or a dangling ref is as good as none.
                return Ok(reference.peel_to_id().ok().map(|id| id.detach()));
            }
        }
        if (4..=40).contains(&base.len()) && base.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(self.repo.rev_parse_single(base).ok().map(|id| id.detach()));
        }
        Ok(None)
    }

    fn peel_commit(&self, id: ObjectId) -> Option<gix::Commit<'_>> {
        self.repo.find_object(id).ok()?.peel_to_commit().ok()
    }

    fn root_tree(&self, rev: &str) -> Result<gix::Tree<'_>> {
        Ok(self.find_commit(rev)?.tree()?)
    }

    fn tree_in(&self, root: &gix::Tree<'_>, path: &[u8]) -> Result<Vec<TreeEntry>> {
        let tree = if path.is_empty() {
            root.clone()
        } else {
            let entry = lookup(root, path)?.ok_or_else(|| Error::PathNotFound(lossy(path)))?;
            if !entry.mode().is_tree() {
                return Err(Error::WrongKind { path: lossy(path), expected: "directory" });
            }
            entry.object()?.into_tree()
        };

        let mut entries = Vec::new();
        for entry in tree.iter() {
            let entry = entry?;
            let kind = entry_kind(entry.mode());
            let size = if kind.is_blob() {
                Some(self.repo.find_header(entry.object_id())?.size())
            } else {
                None
            };
            let path_bytes = join(path, entry.filename());
            entries.push(TreeEntry {
                name: lossy(entry.filename()),
                path: lossy(&path_bytes),
                path_bytes,
                kind,
                id: entry.object_id().to_string(),
                size,
            });
        }
        entries.sort_by_cached_key(|entry| (!entry.kind.is_dir(), entry.name.to_lowercase(), entry.name.clone()));
        Ok(entries)
    }

    fn file_in(&self, root: &gix::Tree<'_>, path: &[u8]) -> Result<File> {
        let entry = self.blob_entry(root, path)?;
        let kind = entry_kind(entry.mode());
        let id = entry.object_id();
        let size = self.repo.find_header(id)?.size();
        let content = if size > MAX_FILE_SIZE {
            FileContent::TooLarge
        } else {
            classify(entry.object()?.detach().data)
        };
        let name = path.rsplit(|b| *b == b'/').next().unwrap_or(path);
        Ok(File {
            name: lossy(name),
            path: lossy(path),
            path_bytes: path.to_vec(),
            kind,
            id: id.to_string(),
            size,
            content,
        })
    }

    fn blob_entry<'r>(&'r self, root: &gix::Tree<'r>, path: &[u8]) -> Result<gix::object::tree::Entry<'r>> {
        if path.is_empty() {
            return Err(Error::WrongKind { path: String::new(), expected: "file" });
        }
        let entry = lookup(root, path)?.ok_or_else(|| Error::PathNotFound(lossy(path)))?;
        if !entry_kind(entry.mode()).is_blob() {
            return Err(Error::WrongKind { path: lossy(path), expected: "file" });
        }
        Ok(entry)
    }

    /// What is at `path` in `commit`: its object id and mode, so that a
    /// mode-only change (such as `chmod +x`) counts as a change.
    fn entry_at(&self, commit: &gix::Commit<'_>, path: &[u8]) -> Result<Option<(ObjectId, EntryMode)>> {
        Ok(lookup(&commit.tree()?, path)?.map(|entry| (entry.object_id(), entry.mode())))
    }

    fn summarize(&self, commit: &gix::Commit<'_>) -> Result<CommitSummary> {
        Ok(CommitSummary {
            id: commit.id.to_string(),
            short_id: commit.id().shorten_or_id().to_string(),
            summary: commit.message()?.summary().to_str_lossy().into_owned(),
            author: signature(commit.author()?),
        })
    }
}

/// A signature as plain data. A malformed date does not fail: it keeps
/// whatever seconds can be read (else the Unix epoch), in UTC.
fn signature(sig: gix::actor::SignatureRef<'_>) -> Signature {
    let (seconds, offset) = match sig.time() {
        Ok(time) => (time.seconds, time.offset),
        Err(_) => (sig.seconds(), 0),
    };
    let offset = FixedOffset::east_opt(offset).unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
    let utc = DateTime::<Utc>::from_timestamp(seconds, 0).unwrap_or_default();
    Signature {
        name: sig.name.to_str_lossy().into_owned(),
        email: sig.email.to_str_lossy().into_owned(),
        time: offset.from_utc_datetime(&utc.naive_utc()),
    }
}

/// The committer time in seconds, for ordering; 0 when it cannot be read at all.
fn commit_seconds(commit: &gix::Commit<'_>) -> i64 {
    commit
        .committer()
        .map(|sig| sig.time().map(|time| time.seconds).unwrap_or_else(|_| sig.seconds()))
        .unwrap_or(0)
}

/// The entry at the already normalized, `/`-separated `path` under `tree`.
fn lookup<'r>(tree: &gix::Tree<'r>, path: &[u8]) -> Result<Option<gix::object::tree::Entry<'r>>> {
    Ok(tree.lookup_entry(path.split(|b| *b == b'/'))?)
}

fn trim_slashes(path: &[u8]) -> &[u8] {
    let start = path.iter().position(|b| *b != b'/').unwrap_or(path.len());
    let end = path.iter().rposition(|b| *b != b'/').map_or(start, |i| i + 1);
    &path[start..end.max(start)]
}

fn lossy(bytes: &[u8]) -> String {
    bytes.to_str_lossy().into_owned()
}

fn entry_kind(mode: EntryMode) -> EntryKind {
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
fn normalize_path(path: &[u8]) -> Result<Vec<u8>> {
    let parts: Vec<&[u8]> = path.split(|b| *b == b'/').filter(|part| !part.is_empty()).collect();
    if parts.iter().any(|part| *part == b"." || *part == b"..") {
        return Err(Error::PathNotFound(lossy(path)));
    }
    Ok(parts.join(&b'/'))
}

fn join(dir: &[u8], name: &BStr) -> Vec<u8> {
    if dir.is_empty() { name.to_vec() } else { [dir, b"/", name.as_bytes()].concat() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_normalized() {
        assert_eq!(normalize_path(b"").unwrap(), b"");
        assert_eq!(normalize_path(b"/").unwrap(), b"");
        assert_eq!(normalize_path(b"/src//lib.rs/").unwrap(), b"src/lib.rs");
        assert!(normalize_path(b"../etc/passwd").is_err());
        assert!(normalize_path(b"src/./lib.rs").is_err());
    }

    #[test]
    fn content_is_classified() {
        assert_eq!(classify(b"hello\n".to_vec()), FileContent::Text("hello\n".into()));
        assert_eq!(classify(vec![b'a', 0, b'b']), FileContent::Binary);
        assert_eq!(classify(vec![0xff, 0xfe]), FileContent::Binary);
    }
}

//! Builds a real bare repository with the `git` CLI and browses it.

use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

use rip_browse::{Browser, EntryKind, Error, FileContent, MAX_FILE_SIZE};
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Ada")
        .env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .env("GIT_COMMITTER_NAME", "Ada")
        .env("GIT_COMMITTER_EMAIL", "ada@example.com")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn commit(work: &Path, date: &str, message: &str) {
    git(work, &["add", "-A"]);
    let out = Command::new("git")
        .current_dir(work)
        .args(["commit", "-q", "-m", message])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Ada")
        .env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .env("GIT_COMMITTER_NAME", "Ada")
        .env("GIT_COMMITTER_EMAIL", "ada@example.com")
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// `<root>/ada/demo.git` with:
///
/// * `main`: 3 commits; README.md, src/lib.rs, src/bin/tool.rs, logo.bin, big.txt, run.sh (executable)
/// * `feature`: one more commit on top of the second
/// * tags `v0.1` (lightweight) and `v1.0` (annotated)
fn fixture() -> (TempDir, Browser) {
    let tmp = TempDir::new().unwrap();
    let work = tmp.path().join("work");
    fs::create_dir_all(work.join("src/bin")).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);

    fs::write(work.join("README.md"), "# Demo\n\nHello.\n").unwrap();
    fs::write(work.join("src/lib.rs"), "pub fn one() -> u8 { 1 }\n").unwrap();
    commit(&work, "2026-01-01T10:00:00+01:00", "Initial commit");
    git(&work, &["tag", "v0.1"]);

    fs::write(work.join("src/bin/tool.rs"), "fn main() {}\n").unwrap();
    fs::write(work.join("logo.bin"), [0x89, b'P', b'N', b'G', 0, 1, 2]).unwrap();
    fs::write(work.join("run.sh"), "#!/bin/sh\necho hi\n").unwrap();
    fs::set_permissions(work.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    commit(&work, "2026-01-02T10:00:00+01:00", "Add the tool\n\nIt does nothing yet.");

    git(&work, &["checkout", "-q", "-b", "feature"]);
    fs::write(work.join("feature.txt"), "wip\n").unwrap();
    commit(&work, "2026-01-04T10:00:00+01:00", "Start a feature");

    git(&work, &["checkout", "-q", "main"]);
    fs::write(work.join("src/lib.rs"), "pub fn one() -> u8 { 1 }\npub fn two() -> u8 { 2 }\n").unwrap();
    fs::write(work.join("big.txt"), "x".repeat(MAX_FILE_SIZE as usize + 1)).unwrap();
    commit(&work, "2026-01-03T10:00:00+01:00", "Add two");
    git(&work, &["tag", "-a", "v1.0", "-m", "First release"]);

    let root = tmp.path().join("repos");
    fs::create_dir_all(root.join("ada")).unwrap();
    git(tmp.path(), &["clone", "-q", "--bare", "work", "repos/ada/demo.git"]);
    // A bare clone only copies the checked-out branch's ref as a branch; push the rest.
    git(&work, &["push", "-q", "../repos/ada/demo.git", "feature", "--tags"]);
    git(tmp.path(), &["init", "-q", "--bare", "-b", "main", "repos/ada/empty.git"]);
    fs::create_dir_all(root.join("ada/not-a-repo")).unwrap();

    (tmp, Browser::new(root))
}

#[test]
fn lists_and_opens_repositories() {
    let (_tmp, browser) = fixture();
    let names: Vec<_> = browser.list().unwrap().into_iter().map(|r| format!("{}/{}", r.owner, r.name)).collect();
    assert_eq!(names, ["ada/demo", "ada/empty"]);

    assert!(matches!(browser.open("ada", "nope"), Err(Error::RepoNotFound)));
    assert!(matches!(browser.open("..", "ada"), Err(Error::RepoNotFound)));
    assert!(matches!(browser.open("ada", "../ada/demo"), Err(Error::RepoNotFound)));
    assert!(Browser::new("/definitely/missing").list().unwrap().is_empty());
}

#[test]
fn empty_repository() {
    let (_tmp, browser) = fixture();
    let repo = browser.open("ada", "empty").unwrap();
    assert!(repo.is_empty().unwrap());
    assert_eq!(repo.default_rev().unwrap(), None);
    assert_eq!(repo.head_branch().unwrap().as_deref(), Some("main"));
    assert!(repo.branches().unwrap().is_empty());
    assert!(matches!(repo.tree("HEAD", ""), Err(Error::RevNotFound(_))));
}

#[test]
fn branches_and_tags() {
    let (_tmp, browser) = fixture();
    let repo = browser.open("ada", "demo").unwrap();
    assert!(!repo.is_empty().unwrap());
    assert_eq!(repo.default_rev().unwrap().as_deref(), Some("main"));

    let branches = repo.branches().unwrap();
    let names: Vec<_> = branches.iter().map(|b| (b.name.as_str(), b.is_head)).collect();
    // `feature`'s tip is newer, so it comes first.
    assert_eq!(names, [("feature", false), ("main", true)]);
    assert_eq!(branches[1].commit.summary, "Add two");
    assert_eq!(branches[1].commit.author.name, "Ada");
    assert_eq!(branches[1].commit.author.time.to_rfc3339(), "2026-01-03T10:00:00+01:00");

    let names = repo.branch_names(usize::MAX).unwrap();
    assert_eq!(names.names, branches.iter().map(|b| b.name.clone()).collect::<Vec<_>>());
    assert_eq!(names.total, branches.len());
    // Cut to one, the default branch is the one that stays.
    let one = repo.branch_names(1).unwrap();
    let head = branches.iter().find(|b| b.is_head).unwrap().name.clone();
    assert_eq!((one.names, one.head, one.total), (vec![head.clone()], Some(head), branches.len()));

    let tags = repo.tags().unwrap();
    let names = repo.tag_names(usize::MAX).unwrap();
    assert_eq!(names.names, tags.iter().map(|t| t.name.clone()).collect::<Vec<_>>());
    assert_eq!(tags.len(), 2);
    assert_eq!(tags[0].name, "v1.0");
    assert_eq!(tags[0].message.as_deref(), Some("First release"));
    assert_eq!(tags[0].commit.id, branches[1].commit.id);
    assert_eq!(tags[1].name, "v0.1");
    assert_eq!(tags[1].message, None);
    assert_eq!(tags[1].commit.summary, "Initial commit");
}

#[test]
fn tree_listing() {
    let (_tmp, browser) = fixture();
    let repo = browser.open("ada", "demo").unwrap();

    let root = repo.tree("main", "").unwrap();
    let listed: Vec<_> = root.iter().map(|e| (e.name.as_str(), e.kind)).collect();
    assert_eq!(
        listed,
        [
            ("src", EntryKind::Dir),
            ("big.txt", EntryKind::File),
            ("logo.bin", EntryKind::File),
            ("README.md", EntryKind::File),
            ("run.sh", EntryKind::Executable),
        ]
    );
    assert_eq!(root[0].size, None);
    assert_eq!(root[3].size, Some("# Demo\n\nHello.\n".len() as u64));

    let src = repo.tree("main", "/src/").unwrap();
    let paths: Vec<_> = src.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["src/bin", "src/lib.rs"]);

    // Older revisions and other branches.
    let first: Vec<_> = repo.tree("v0.1", "").unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(first, ["src", "README.md"]);
    assert!(repo.tree("feature", "").unwrap().iter().any(|e| e.name == "feature.txt"));
    assert!(repo.tree("main~2", "src/bin").is_err());

    assert!(matches!(repo.tree("main", "nope"), Err(Error::PathNotFound(_))));
    assert!(matches!(repo.tree("main", "README.md"), Err(Error::WrongKind { .. })));
    assert!(matches!(repo.tree("main", "../.."), Err(Error::PathNotFound(_))));
    assert!(matches!(repo.tree("no-such-branch", ""), Err(Error::RevNotFound(_))));
    assert!(matches!(repo.tree("--all", ""), Err(Error::RevNotFound(_))));
}

#[test]
fn files() {
    let (_tmp, browser) = fixture();
    let repo = browser.open("ada", "demo").unwrap();

    let lib = repo.file("main", "src/lib.rs").unwrap();
    assert_eq!(lib.name, "lib.rs");
    assert_eq!(lib.kind, EntryKind::File);
    assert!(lib.text().unwrap().contains("two"));
    let old = repo.file("v0.1", "src/lib.rs").unwrap();
    assert!(!old.text().unwrap().contains("two"));

    assert_eq!(repo.file("main", "logo.bin").unwrap().content, FileContent::Binary);
    let big = repo.file("main", "big.txt").unwrap();
    assert_eq!(big.content, FileContent::TooLarge);
    assert_eq!(big.size, MAX_FILE_SIZE + 1);
    assert_eq!(repo.raw("main", "big.txt").unwrap().len() as u64, MAX_FILE_SIZE + 1);
    assert_eq!(repo.file("main", "run.sh").unwrap().kind, EntryKind::Executable);

    assert!(matches!(repo.file("main", "src"), Err(Error::WrongKind { .. })));
    assert!(matches!(repo.file("main", ""), Err(Error::WrongKind { .. })));
    assert!(matches!(repo.file("main", "missing.rs"), Err(Error::PathNotFound(_))));
}

#[test]
fn readme() {
    let (_tmp, browser) = fixture();
    let repo = browser.open("ada", "demo").unwrap();
    let readme = repo.readme("main", "").unwrap().unwrap();
    assert_eq!(readme.file.name, "README.md");
    assert!(readme.is_markdown);
    assert!(readme.file.text().unwrap().starts_with("# Demo"));
    assert_eq!(repo.readme("main", "src").unwrap(), None);
}

#[test]
fn log_and_commit() {
    let (_tmp, browser) = fixture();
    let repo = browser.open("ada", "demo").unwrap();

    let log = repo.log("main", "", 0, 10).unwrap();
    let summaries: Vec<_> = log.commits.iter().map(|c| c.summary.as_str()).collect();
    assert_eq!(summaries, ["Add two", "Add the tool", "Initial commit"]);
    assert!(!log.has_more);

    let page = repo.log("main", "", 1, 1).unwrap();
    assert_eq!(page.commits[0].summary, "Add the tool");
    assert!(page.has_more);

    let feature = repo.log("feature", "", 0, 10).unwrap();
    assert_eq!(feature.commits[0].summary, "Start a feature");
    assert_eq!(feature.commits.len(), 3);

    // Only commits that touched the path.
    let lib: Vec<_> = repo.log("main", "src/lib.rs", 0, 10).unwrap().commits.into_iter().map(|c| c.summary).collect();
    assert_eq!(lib, ["Add two", "Initial commit"]);
    let bin: Vec<_> = repo.log("main", "src/bin", 0, 10).unwrap().commits.into_iter().map(|c| c.summary).collect();
    assert_eq!(bin, ["Add the tool"]);

    let detail = repo.commit(&log.commits[1].short_id).unwrap();
    assert_eq!(detail.id, log.commits[1].id);
    assert_eq!(detail.summary, "Add the tool");
    assert_eq!(detail.body, "It does nothing yet.");
    assert_eq!(detail.parents, [log.commits[2].id.clone()]);
    assert_eq!(detail.committer.email, "ada@example.com");
    assert!(repo.commit("main~2").unwrap().parents.is_empty());
    assert_eq!(repo.commit_id("v1.0").unwrap(), log.commits[0].id);
}

/// A repository built to hit the review findings: a tag named like a branch,
/// a mode-only change, a merge that throws away a side branch's change, a
/// file name that is not UTF-8, a symlinked README and a branch whose tip
/// has a malformed date.
#[test]
fn odd_repositories() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, os::unix::fs::symlink};

    let tmp = TempDir::new().unwrap();
    let work = tmp.path().join("work");
    fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    fs::write(work.join("a.txt"), "one\n").unwrap();
    commit(&work, "2026-01-01T10:00:00+00:00", "c1");
    git(&work, &["tag", "main"]); // same name as the branch, at the old commit

    fs::set_permissions(work.join("a.txt"), fs::Permissions::from_mode(0o755)).unwrap();
    commit(&work, "2026-01-02T10:00:00+00:00", "chmod");

    // A side branch changes a.txt, and the merge keeps main's version.
    git(&work, &["checkout", "-q", "-b", "side"]);
    fs::write(work.join("a.txt"), "side\n").unwrap();
    commit(&work, "2026-01-03T10:00:00+00:00", "side change");
    git(&work, &["checkout", "-q", "main"]);
    git(&work, &["merge", "-q", "-s", "ours", "--no-edit", "side"]);

    fs::write(work.join(OsStr::from_bytes(b"caf\xe9.txt")), "latin1\n").unwrap();
    symlink("a.txt", work.join("README.md")).unwrap();
    commit(&work, "2026-01-05T10:00:00+00:00", "odd names");

    let root = tmp.path().join("repos");
    fs::create_dir_all(root.join("ada")).unwrap();
    git(tmp.path(), &["clone", "-q", "--bare", "work", "repos/ada/odd.git"]);
    let bare = root.join("ada/odd.git");
    git(&work, &["push", "-q", bare.to_str().unwrap(), "--tags"]);

    // A commit whose date does not fit in an i64, and one gix cannot decode at all.
    let tree = git(&bare, &["rev-parse", "main^{tree}"]);
    let write_commit = |branch: &str, date: &str| {
        let raw = format!("tree {tree}\nauthor A <a@x> {date}\ncommitter A <a@x> {date}\n\nbad date\n");
        let file = tmp.path().join(branch);
        fs::write(&file, raw).unwrap();
        let id = git(&bare, &["hash-object", "-t", "commit", "-w", "--literally", file.to_str().unwrap()]);
        git(&bare, &["update-ref", &format!("refs/heads/{branch}"), &id]);
    };
    write_commit("broken", "99999999999999999999 +0000");
    write_commit("garbage", "notanumber +0000");

    let repo = Browser::new(&root).open("ada", "odd").unwrap();

    // 1. The branch wins over the tag of the same name; full names pick either.
    let branches = repo.branches().unwrap();
    let main = branches.iter().find(|b| b.name == "main").unwrap();
    assert_eq!(main.full_name, "refs/heads/main");
    assert_eq!(repo.commit("main").unwrap().summary, "odd names");
    assert_eq!(repo.commit_id(&main.full_name).unwrap(), main.commit.id);
    let tag = repo.tags().unwrap().into_iter().find(|t| t.name == "main").unwrap();
    assert_eq!(tag.full_name, "refs/tags/main");
    assert_eq!(repo.commit(&tag.full_name).unwrap().summary, "c1");

    // 2. Only names and hashes, plus ~N / ^N.
    for rev in [":/c1", "HEAD^{/c1}", "main@{0}", "@{-1}", "main:a.txt", "main..side", "main^{tree}", "refs/remotes/x"] {
        assert!(matches!(repo.commit(rev), Err(Error::RevNotFound(_))), "{rev} should be refused");
    }
    assert_eq!(repo.commit("main~1^2").unwrap().summary, "side change");
    assert_eq!(repo.commit("main^").unwrap().summary, "Merge branch 'side'");
    assert_eq!(repo.commit("main^0").unwrap().summary, "odd names");
    assert_eq!(repo.commit("main~99999999999").err().map(|e| e.is_not_found()), Some(true));
    let short = &main.commit.id[..8];
    assert_eq!(repo.commit(short).unwrap().id, main.commit.id);

    // 3. The page size is capped.
    assert!(repo.log("main", "", 0, 10_000).unwrap().commits.len() <= rip_browse::MAX_LOG_LIMIT);

    // 6. The broken branch shows up with a fallback date, and its log works;
    //    the undecodable one is left out instead of failing the list.
    assert!(!branches.iter().any(|b| b.name == "garbage"));
    let broken = branches.iter().find(|b| b.name == "broken").unwrap();
    assert_eq!(broken.commit.author.time.timestamp(), 0);
    assert_eq!(repo.log("broken", "", 0, 5).unwrap().commits[0].summary, "bad date");

    // 7. The chmod counts; the side branch's discarded change and the merge do not.
    let a: Vec<_> = repo.log("main", "a.txt", 0, 10).unwrap().commits.into_iter().map(|c| c.summary).collect();
    assert_eq!(a, ["chmod", "c1"]);
    // Without a path everything shows.
    assert_eq!(repo.log("main", "", 0, 10).unwrap().commits.len(), 5);

    // 8. A name that is not UTF-8 can be opened through its path bytes.
    let entry = repo.tree("main", "").unwrap().into_iter().find(|e| e.name.starts_with("caf")).unwrap();
    assert_eq!(entry.path_bytes, b"caf\xe9.txt");
    assert_eq!(repo.file("main", &entry.path_bytes).unwrap().text(), Some("latin1\n"));
    assert_eq!(repo.raw("main", &entry.path_bytes).unwrap(), b"latin1\n");
    assert_eq!(repo.log("main", &entry.path_bytes, 0, 10).unwrap().commits.len(), 1);

    // A symlinked README is not shown as the README.
    assert_eq!(repo.readme("main", "").unwrap(), None);
}

#[test]
fn split_rev_path() {
    use rip_browse::RefKind;

    let tmp = TempDir::new().unwrap();
    let work = tmp.path().join("work");
    fs::create_dir_all(work.join("src")).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    fs::write(work.join("src/lib.rs"), "one\n").unwrap();
    commit(&work, "2026-01-01T10:00:00+00:00", "c1");
    git(&work, &["tag", "feature"]); // clashes with the branch feature/login below
    git(&work, &["tag", "v1.0"]);
    let tree = git(&work, &["rev-parse", "HEAD^{tree}"]);
    git(&work, &["tag", "tree-tag", &tree]); // leads to a tree, not a commit
    let c1 = git(&work, &["rev-parse", "HEAD"]);
    fs::write(work.join("src/lib.rs"), "two\n").unwrap();
    commit(&work, "2026-01-02T10:00:00+00:00", "c2");
    git(&work, &["branch", "feature/login"]);
    let c2 = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["tag", "main", &c1]); // same name as the branch, at the old commit

    let root = tmp.path().join("repos");
    fs::create_dir_all(root.join("ada")).unwrap();
    git(tmp.path(), &["clone", "-q", "--bare", "work", "repos/ada/split.git"]);
    let bare = root.join("ada/split.git");
    git(&work, &["push", "-q", bare.to_str().unwrap(), "--all"]);
    git(&work, &["push", "-q", bare.to_str().unwrap(), "--tags"]);
    let repo = Browser::new(&root).open("ada", "split").unwrap();

    let split = |rest: &str| {
        repo.split_rev_path(rest)
            .unwrap()
            .map(|at| (at.name, at.kind, String::from_utf8(at.path).unwrap()))
    };
    let at = |name: &str, kind, path: &str| Some((name.to_owned(), kind, path.to_owned()));

    assert_eq!(split("main"), at("main", RefKind::Branch, ""));
    assert_eq!(split("/main/src/lib.rs/"), at("main", RefKind::Branch, "src/lib.rs"));
    // The longest name wins, so the branch `feature/login` beats the tag `feature`.
    assert_eq!(split("feature/login/src/lib.rs"), at("feature/login", RefKind::Branch, "src/lib.rs"));
    assert_eq!(split("feature/src"), at("feature", RefKind::Tag, "src"));
    assert_eq!(split("v1.0/src"), at("v1.0", RefKind::Tag, "src"));
    // A prefix of a name is not that name.
    assert_eq!(split("mainline/src"), None);
    assert_eq!(split("feature/log"), at("feature", RefKind::Tag, "log"));
    // A tag of a tree cannot be browsed.
    assert_eq!(split("tree-tag"), None);

    // The branch wins over the tag of the same name, and `rev` says which one it is.
    let main = repo.split_rev_path("main/src/lib.rs").unwrap().unwrap();
    assert_eq!(main.rev, "refs/heads/main");
    assert_eq!(main.commit, c2);
    assert_eq!(repo.file(&main.rev, &main.path).unwrap().text(), Some("two\n"));
    let feature = repo.split_rev_path("feature").unwrap().unwrap();
    assert_eq!((feature.rev.as_str(), feature.commit.as_str()), ("refs/tags/feature", c1.as_str()));

    // A full hash, but no abbreviations, suffixes or other rev-parse syntax.
    let hashed = repo.split_rev_path(format!("{c1}/src/lib.rs")).unwrap().unwrap();
    assert_eq!((hashed.kind, hashed.rev.as_str(), hashed.path.as_slice()), (RefKind::Commit, c1.as_str(), &b"src/lib.rs"[..]));
    for rest in [&c1[..7], &format!("{c1}x"), "main~1", "main^", "HEAD", "@{-1}", ":/c1", "-n", "", "/", "../main"] {
        assert_eq!(split(rest), None, "{rest:?}");
    }
    assert_eq!(split(&"0".repeat(40)), None); // a hash of nothing
}

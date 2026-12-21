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

    let tags = repo.tags().unwrap();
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

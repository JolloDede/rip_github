//! Creating repositories: the one function both the JSON API handler and the
//! HTML form handler call, so they cannot drift apart.
//!
//! The types it speaks in live in `rip_api` (see `rip_api::repo`).

use std::{io, path::Path, process::Command};

use anyhow::{Context, anyhow};
use chrono::Utc;
use rip_api::{CreateRepoError, CreateRepoRequest, RepoInfo, repo_disk_path, repo_page};

use crate::db::{
    Db,
    models::{Repo, User},
};

/// Why [`create_repo`] did not create a repository.
#[derive(Debug)]
pub enum CreateRepoFailure {
    /// The request broke a rule; show it to the user (`err.status()`, `err.field()`, `err.to_string()`).
    Rejected(CreateRepoError),
    /// Database or filesystem trouble. Log it and answer `500` / `ApiErrorBody::internal()`.
    Internal(anyhow::Error),
}

impl From<CreateRepoError> for CreateRepoFailure {
    fn from(err: CreateRepoError) -> Self {
        CreateRepoFailure::Rejected(err)
    }
}

/// Creates repository `req.name` for `owner`.
///
/// 1. `req.normalized()`, then `validate()`; a broken rule is `Rejected`.
/// 2. Insert the `repo` row (owner_id, name, description, visibility,
///    path = absolute `repo_disk_path(repos_root, &owner.username, &name)`,
///    created_at = now). A unique violation on `repo_owner_name_unique` is
///    `Rejected(NameTaken)`.
/// 3. `git init --bare` at that path (creating parent directories). If it
///    fails, the row is not kept: 2 and 3 run in one transaction, committed
///    only after the init succeeds. If the commit fails, the new directory is
///    removed again.
///
/// A path that already exists on disk is never reused or removed: that is
/// `Internal`, and the row is rolled back.
///
/// Returns the stored row.
pub async fn create_repo(
    db: &Db,
    repos_root: &Path,
    owner: &User,
    req: CreateRepoRequest,
) -> Result<Repo, CreateRepoFailure> {
    let req = req.normalized();
    req.validate()?;

    let path = std::path::absolute(repo_disk_path(repos_root, &owner.username, &req.name))
        .context("resolving the repository path")
        .map_err(CreateRepoFailure::Internal)?;
    let path_str = path
        .to_str()
        .ok_or_else(|| anyhow!("repository path {} is not UTF-8", path.display()))
        .map_err(CreateRepoFailure::Internal)?
        .to_string();

    let mut tx = db.begin().await.map_err(internal)?;
    let repo: sqlx::Result<Repo> = sqlx::query_as(
        "INSERT INTO repo (owner_id, name, description, visibility, path, created_at)
         VALUES (?, ?, ?, ?, ?, ?) RETURNING *",
    )
    .bind(owner.id)
    .bind(&req.name)
    .bind(&req.description)
    .bind(req.visibility)
    .bind(&path_str)
    .bind(Utc::now())
    .fetch_one(&mut *tx)
    .await;
    let repo = match repo {
        Ok(repo) => repo,
        Err(err) if is_unique_violation(&err) => {
            // SQLite names only one of the clashing indexes, and for an exact
            // duplicate that is `repo_path_unique`, so ask which case it is.
            let (taken,): (bool,) = sqlx::query_as(
                "SELECT EXISTS (SELECT 1 FROM repo WHERE owner_id = ? AND name = ? COLLATE NOCASE)",
            )
            .bind(owner.id)
            .bind(&req.name)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
            // Otherwise an older row without an owner holds the path: not the user's doing.
            return Err(if taken {
                CreateRepoFailure::Rejected(CreateRepoError::NameTaken)
            } else {
                internal(err)
            });
        }
        Err(err) => return Err(internal(err)),
    };

    // On any early return below, dropping `tx` rolls the row back.
    let init_path = path.clone();
    tokio::task::spawn_blocking(move || init_bare(&init_path))
        .await
        .map_err(internal)?
        .map_err(CreateRepoFailure::Internal)?;

    if let Err(err) = tx.commit().await {
        remove_repo_dir(&path);
        return Err(internal(err));
    }

    Ok(repo)
}

/// The repositories `owner_id` owns, newest first.
pub async fn repos_owned_by(db: &Db, owner_id: i64) -> sqlx::Result<Vec<Repo>> {
    sqlx::query_as("SELECT * FROM repo WHERE owner_id = ? ORDER BY created_at DESC, id DESC")
        .bind(owner_id)
        .fetch_all(db)
        .await
}

/// The API view of `repo`, whose owner is `owner_username`.
pub fn repo_info(repo: &Repo, owner_username: &str) -> RepoInfo {
    RepoInfo {
        id: repo.id,
        owner: owner_username.to_string(),
        name: repo.name.clone(),
        description: repo.description.clone(),
        visibility: repo.visibility,
        html_path: repo_page(owner_username, &repo.name),
        created_at: repo.created_at,
    }
}

fn internal(err: impl Into<anyhow::Error>) -> CreateRepoFailure {
    CreateRepoFailure::Internal(err.into())
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .is_some_and(|db_err| db_err.is_unique_violation())
}

/// Runs `git init --bare` at `path`, creating parent directories. Refuses a
/// path that already exists, so an unrelated directory is never adopted, and
/// on failure leaves nothing at `path`.
fn init_bare(path: &Path) -> anyhow::Result<()> {
    if path.symlink_metadata().is_ok() {
        return Err(anyhow!("{} already exists", path.display()));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }

    let output = Command::new("git")
        .arg("init")
        .arg("--bare")
        // What the quick setup on an empty repository pushes. Git's own
        // default depends on its version and the server's configuration.
        .arg("--initial-branch=main")
        .arg("--quiet")
        .arg(path)
        // A server started from inside a git hook must not init into that repository.
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output();
    let failure = match output {
        Ok(output) if output.status.success() => return Ok(()),
        Ok(output) => anyhow!(
            "git init --bare {} failed ({}): {}",
            path.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(err) => anyhow::Error::new(err).context("running git"),
    };
    remove_repo_dir(path);
    Err(failure)
}

/// Points `HEAD` at a branch that exists. Call it after a push.
///
/// A new repository's `HEAD` names `main`. If the first push only brings other
/// branches, `HEAD` leads nowhere: clones check out nothing and the code
/// browser has to guess. Then `main`, `master` or else the first branch by name
/// becomes the default. A `HEAD` that already leads to a commit is left alone.
///
/// The push itself has succeeded by then, so trouble is only logged.
pub async fn ensure_head(repo: &Path) {
    if let Err(err) = try_ensure_head(repo).await {
        tracing::error!("setting HEAD of {}: {err:#}", repo.display());
    }
}

async fn try_ensure_head(repo: &Path) -> anyhow::Result<()> {
    let git = |args: &[&str]| {
        let mut command = tokio::process::Command::new("git");
        command
            .arg("--git-dir")
            .arg(repo)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE");
        command
    };

    let head = git(&["rev-parse", "--verify", "--quiet", "HEAD"]).output().await?;
    if head.status.success() {
        return Ok(());
    }
    let output = git(&["for-each-ref", "--format=%(refname)", "refs/heads"]).output().await?;
    anyhow::ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr).trim());
    let branches = String::from_utf8(output.stdout)?;
    let branches: Vec<&str> = branches.lines().collect();
    let Some(branch) = ["refs/heads/main", "refs/heads/master"]
        .into_iter()
        .find(|name| branches.contains(name))
        .or(branches.first().copied())
    else {
        return Ok(());
    };
    let output = git(&["symbolic-ref", "HEAD", branch]).output().await?;
    anyhow::ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr).trim());
    Ok(())
}

/// Best-effort removal of a repository directory this module created.
fn remove_repo_dir(path: &Path) {
    match std::fs::remove_dir_all(path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => tracing::error!("removing {}: {err}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use rip_api::Visibility;

    use super::*;
    use crate::test_util::{TempDir, test_db, test_user};

    fn req(name: &str) -> CreateRepoRequest {
        CreateRepoRequest {
            name: name.into(),
            ..Default::default()
        }
    }

    async fn repo_count(db: &Db) -> i64 {
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM repo")
            .fetch_one(db)
            .await
            .unwrap();
        count
    }

    fn rejected(result: Result<Repo, CreateRepoFailure>) -> CreateRepoError {
        match result {
            Err(CreateRepoFailure::Rejected(err)) => err,
            other => panic!("expected Rejected, got {other:?}"),
        }
    }

    fn is_internal(result: &Result<Repo, CreateRepoFailure>) -> bool {
        matches!(result, Err(CreateRepoFailure::Internal(_)))
    }

    #[tokio::test]
    async fn lists_only_the_owners_repositories_newest_first() {
        let db = test_db().await;
        let root = TempDir::new();
        let ada = test_user(&db, "ada").await;
        let bob = test_user(&db, "bob").await;
        create_repo(&db, root.path(), &ada, req("first")).await.unwrap();
        create_repo(&db, root.path(), &bob, req("bobs")).await.unwrap();
        create_repo(&db, root.path(), &ada, req("second")).await.unwrap();

        let names: Vec<String> = repos_owned_by(&db, ada.id)
            .await
            .unwrap()
            .into_iter()
            .map(|repo| repo.name)
            .collect();
        assert_eq!(names, ["second", "first"]);
    }

    #[tokio::test]
    async fn creates_row_and_bare_repository() {
        let db = test_db().await;
        let root = TempDir::new();
        let owner = test_user(&db, "ada").await;

        let repo = create_repo(
            &db,
            root.path(),
            &owner,
            CreateRepoRequest {
                name: "  rip_git ".into(),
                description: " A git host ".into(),
                visibility: Visibility::Private,
            },
        )
        .await
        .unwrap();

        assert_eq!(repo.name, "rip_git");
        assert_eq!(repo.description, "A git host");
        assert_eq!(repo.visibility, Visibility::Private);
        assert_eq!(repo.owner_id, Some(owner.id));
        let expected = root.path().join("ada").join("rip_git.git");
        assert_eq!(Path::new(&repo.path), expected);
        assert!(Path::new(&repo.path).is_absolute());

        let stored: Repo = sqlx::query_as("SELECT * FROM repo WHERE id = ?")
            .bind(repo.id)
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(stored, repo);

        // A bare repository: HEAD and objects/ at the top, no work tree.
        assert!(expected.join("HEAD").is_file());
        assert!(expected.join("objects").is_dir());
        let head = std::fs::read_to_string(expected.join("HEAD")).unwrap();
        assert_eq!(head, "ref: refs/heads/main\n");
        let config = std::fs::read_to_string(expected.join("config")).unwrap();
        assert!(config.contains("bare = true"), "{config}");

        let info = repo_info(&repo, &owner.username);
        assert_eq!(info.html_path, "/ada/rip_git");
        assert_eq!(info.owner, "ada");
    }

    #[tokio::test]
    async fn head_follows_the_first_push_only() {
        let db = test_db().await;
        let root = TempDir::new();
        let owner = test_user(&db, "ada").await;
        let repo = create_repo(&db, root.path(), &owner, req("site")).await.unwrap();
        let path = Path::new(&repo.path);
        let head = || std::fs::read_to_string(path.join("HEAD")).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("--git-dir")
                .arg(path)
                .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_string()
        };

        // Nothing pushed yet.
        ensure_head(path).await;
        assert_eq!(head(), "ref: refs/heads/main\n");

        // Only other branches: `master` wins over an earlier name.
        let tree = git(&["hash-object", "-w", "-t", "tree", "/dev/null"]);
        let commit = git(&["commit-tree", &tree, "-m", "first"]);
        git(&["update-ref", "refs/heads/feature/x", &commit]);
        git(&["update-ref", "refs/heads/master", &commit]);
        ensure_head(path).await;
        assert_eq!(head(), "ref: refs/heads/master\n");

        // A HEAD that works stays, even when `main` shows up later.
        git(&["update-ref", "refs/heads/main", &commit]);
        ensure_head(path).await;
        assert_eq!(head(), "ref: refs/heads/master\n");
    }

    #[tokio::test]
    async fn duplicate_name_for_same_owner_is_name_taken() {
        let db = test_db().await;
        let root = TempDir::new();
        let ada = test_user(&db, "ada").await;
        let bob = test_user(&db, "bob").await;

        create_repo(&db, root.path(), &ada, req("Site"))
            .await
            .unwrap();
        assert_eq!(
            rejected(create_repo(&db, root.path(), &ada, req("Site")).await),
            CreateRepoError::NameTaken
        );
        // Case does not matter, and nothing is created on disk for the refused one.
        assert_eq!(
            rejected(create_repo(&db, root.path(), &ada, req("site")).await),
            CreateRepoError::NameTaken
        );
        assert!(!root.path().join("ada/site.git").exists());
        assert!(root.path().join("ada/Site.git/HEAD").is_file());

        // Another owner may use the name.
        create_repo(&db, root.path(), &bob, req("site"))
            .await
            .unwrap();
        assert_eq!(repo_count(&db).await, 2);
    }

    #[tokio::test]
    async fn invalid_requests_are_rejected_without_side_effects() {
        let db = test_db().await;
        let root = TempDir::new();
        let owner = test_user(&db, "ada").await;

        let cases = [
            (req("   "), CreateRepoError::NameEmpty),
            (
                req(&"x".repeat(rip_api::REPO_NAME_MAX + 1)),
                CreateRepoError::NameTooLong,
            ),
            (req("a/b"), CreateRepoError::NameInvalidChars),
            (req("../escape"), CreateRepoError::NameInvalidChars),
            (req(".hidden"), CreateRepoError::NameReserved),
            (req("repo.git"), CreateRepoError::NameReserved),
            (
                CreateRepoRequest {
                    name: "ok".into(),
                    description: "d".repeat(rip_api::REPO_DESCRIPTION_MAX + 1),
                    ..Default::default()
                },
                CreateRepoError::DescriptionTooLong,
            ),
        ];
        for (request, expected) in cases {
            let name = request.name.clone();
            assert_eq!(
                rejected(create_repo(&db, root.path(), &owner, request).await),
                expected,
                "{name:?}"
            );
        }
        assert_eq!(repo_count(&db).await, 0);
        assert!(std::fs::read_dir(root.path()).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn unusable_root_leaves_no_row() {
        let db = test_db().await;
        let dir = TempDir::new();
        let owner = test_user(&db, "ada").await;
        // The root is a file, so the owner directory cannot be created.
        let root = dir.path().join("not-a-dir");
        std::fs::write(&root, "").unwrap();

        let result = create_repo(&db, &root, &owner, req("rip_git")).await;
        assert!(is_internal(&result), "{result:?}");
        assert_eq!(repo_count(&db).await, 0);
    }

    #[tokio::test]
    async fn existing_directory_is_left_alone_and_no_row_is_kept() {
        let db = test_db().await;
        let root = TempDir::new();
        let owner = test_user(&db, "ada").await;
        let existing = root.path().join("ada/rip_git.git");
        std::fs::create_dir_all(&existing).unwrap();
        std::fs::write(existing.join("keep"), "mine").unwrap();

        let result = create_repo(&db, root.path(), &owner, req("rip_git")).await;
        assert!(is_internal(&result), "{result:?}");
        assert_eq!(repo_count(&db).await, 0);
        assert_eq!(
            std::fs::read_to_string(existing.join("keep")).unwrap(),
            "mine"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_git_init_rolls_back_the_row() {
        use std::os::unix::fs::PermissionsExt;

        let db = test_db().await;
        let root = TempDir::new();
        let owner = test_user(&db, "ada").await;
        // The owner directory exists but is read-only, so `git init` cannot create the repository.
        let owner_dir = root.path().join("ada");
        std::fs::create_dir(&owner_dir).unwrap();
        std::fs::set_permissions(&owner_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::create_dir(owner_dir.join("probe")).is_ok() {
            // Running as root: permissions are not enforced, nothing to test.
            std::fs::set_permissions(&owner_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }

        let result = create_repo(&db, root.path(), &owner, req("rip_git")).await;
        std::fs::set_permissions(&owner_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert!(is_internal(&result), "{result:?}");
        assert_eq!(repo_count(&db).await, 0);
        assert!(!owner_dir.join("rip_git.git").exists());

        // The name is free again once the disk is usable.
        create_repo(&db, root.path(), &owner, req("rip_git"))
            .await
            .unwrap();
    }
}

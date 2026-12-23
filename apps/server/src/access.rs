//! Who may read or push a repository. Every git transport (smart HTTP, SSH)
//! and any page that shows repository contents asks [`authorize`], so the
//! rules live in one place:
//!
//! - a public repository is readable by anyone, signed in or not;
//! - a private repository is readable only by its owner, and to everyone
//!   else it does not exist ([`Access::NotFound`], never [`Access::Deny`]);
//! - only the owner can push.
//!
//! Repositories without an owner (rows from before owners existed) are never
//! found.
//!
//! The transport turns the answer into its own reply. A transport that can ask
//! for credentials (HTTP Basic) should ask when `user` is `None` and the answer
//! is not [`Access::Allow`], whether it is `Deny` or `NotFound`: that tells
//! nothing about whether the repository exists, and it lets the owner of a
//! private repository sign in.

use rip_api::Visibility;

use crate::db::{
    Db,
    models::{Repo, RepoGroup, User},
};

/// What a git client wants to do with a repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Fetch or clone: `git-upload-pack` (and `git-upload-archive`).
    Read,
    /// Push: `git-receive-pack`.
    Write,
}

/// The answer of [`authorize`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Allow,
    /// The user may see the repository but not do this (HTTP 403, or 401 for
    /// an anonymous user).
    Deny,
    /// No such repository, or one the user may not know about (HTTP 404, or
    /// 401 for an anonymous user).
    NotFound,
}

/// The access rule itself, for a repository that was already looked up.
/// `repo` is `None` when no repository matched.
pub fn decide(user: Option<&User>, repo: Option<&Repo>, action: Action) -> Access {
    let Some(repo) = repo else {
        return Access::NotFound;
    };
    let Some(owner_id) = repo.owner_id else {
        return Access::NotFound;
    };
    let is_owner = user.is_some_and(|user| user.id == owner_id);

    if !is_owner && repo.visibility == Visibility::Private {
        return Access::NotFound;
    }
    match action {
        Action::Read => Access::Allow,
        Action::Write if is_owner => Access::Allow,
        Action::Write => Access::Deny,
    }
}

/// Whether `user` may know that `group` exists. The same rule as for reading a
/// repository: a public group is for anyone, a private one for its owner. It
/// says nothing about the repositories in the group, which each need [`decide`].
pub fn may_see_group(user: Option<&User>, group: &RepoGroup) -> bool {
    group.visibility == Visibility::Public || owns_group(user, group)
}

/// Whether `user` may change or delete `group`.
pub fn owns_group(user: Option<&User>, group: &RepoGroup) -> bool {
    user.is_some_and(|user| user.id == group.owner_id)
}

/// The repository `name` of user `owner`. Both are compared ignoring case,
/// like the unique indexes, and `name` may carry a `.git` suffix.
pub async fn find_repo(db: &Db, owner: &str, name: &str) -> sqlx::Result<Option<Repo>> {
    let name = name.strip_suffix(".git").unwrap_or(name);
    sqlx::query_as(
        r#"SELECT repo.* FROM repo JOIN "user" ON "user".id = repo.owner_id
           WHERE "user".username = ? COLLATE NOCASE AND repo.name = ? COLLATE NOCASE"#,
    )
    .bind(owner)
    .bind(name)
    .fetch_optional(db)
    .await
}

/// Looks up `owner`/`name` and decides whether `user` (`None` for anonymous)
/// may do `action` with it. On [`Access::Allow`] the repository comes along,
/// so the caller can use its `path`; otherwise it is `None`, so a refused
/// request cannot accidentally reach the repository.
pub async fn authorize(
    db: &Db,
    user: Option<&User>,
    owner: &str,
    name: &str,
    action: Action,
) -> sqlx::Result<(Access, Option<Repo>)> {
    let repo = find_repo(db, owner, name).await?;
    let access = decide(user, repo.as_ref(), action);
    Ok(match access {
        Access::Allow => (access, repo),
        _ => (access, None),
    })
}

/// Test helpers the transports share, so each one checks itself against the
/// same table [`EXPECTED`].
#[cfg(test)]
pub mod matrix {
    use rip_api::{CreateRepoRequest, Visibility};

    use super::{Access, Action};
    use crate::{
        db::{Db, models::User},
        repos::create_repo,
        test_util::test_user,
    };

    /// Who is asking.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Who {
        Anonymous,
        Owner,
        Other,
    }

    /// The whole rule as a table: (who, repository, action, answer).
    pub const EXPECTED: [(Who, Visibility, Action, Access); 12] = {
        use Access::*;
        use Action::*;
        use Visibility::*;
        use Who::*;
        [
            (Anonymous, Public, Read, Allow),
            (Anonymous, Public, Write, Deny),
            (Anonymous, Private, Read, NotFound),
            (Anonymous, Private, Write, NotFound),
            (Owner, Public, Read, Allow),
            (Owner, Public, Write, Allow),
            (Owner, Private, Read, Allow),
            (Owner, Private, Write, Allow),
            (Other, Public, Read, Allow),
            (Other, Public, Write, Deny),
            (Other, Private, Read, NotFound),
            (Other, Private, Write, NotFound),
        ]
    };

    /// Users `ada` (the owner) and `bob`, and two repositories of ada's on
    /// disk under `root`: `pub` (public) and `priv` (private).
    pub struct Fixture {
        pub owner: User,
        pub other: User,
    }

    impl Fixture {
        pub async fn new(db: &Db, root: &std::path::Path) -> Self {
            let owner = test_user(db, "ada").await;
            let other = test_user(db, "bob").await;
            for (name, visibility) in [("pub", Visibility::Public), ("priv", Visibility::Private)] {
                let req = CreateRepoRequest {
                    name: name.into(),
                    visibility,
                    ..Default::default()
                };
                create_repo(db, root, &owner, req).await.unwrap();
            }
            Self { owner, other }
        }

        pub fn user(&self, who: Who) -> Option<&User> {
            match who {
                Who::Anonymous => None,
                Who::Owner => Some(&self.owner),
                Who::Other => Some(&self.other),
            }
        }

        /// The owner and name of the repository with `visibility`.
        pub fn repo(&self, visibility: Visibility) -> (&str, &'static str) {
            let name = match visibility {
                Visibility::Public => "pub",
                Visibility::Private => "priv",
            };
            (&self.owner.username, name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::matrix::{EXPECTED, Fixture};
    use super::*;
    use crate::test_util::{TempDir, test_db};

    #[tokio::test]
    async fn authorize_follows_the_matrix() {
        let db = test_db().await;
        let root = TempDir::new();
        let fx = Fixture::new(&db, root.path()).await;

        for (who, visibility, action, expected) in EXPECTED {
            let (owner, name) = fx.repo(visibility);
            let (access, repo) = authorize(&db, fx.user(who), owner, name, action).await.unwrap();
            assert_eq!(access, expected, "{who:?} {visibility:?} {action:?}");
            assert_eq!(repo.is_some(), expected == Access::Allow);
        }
    }

    #[tokio::test]
    async fn lookup_ignores_case_and_git_suffix() {
        let db = test_db().await;
        let root = TempDir::new();
        let fx = Fixture::new(&db, root.path()).await;

        for name in ["pub", "PUB", "pub.git"] {
            let (access, repo) = authorize(&db, None, "ADA", name, Action::Read).await.unwrap();
            assert_eq!(access, Access::Allow, "{name}");
            assert_eq!(repo.unwrap().name, "pub");
        }
        let owner = Some(&fx.owner);
        for (owner_name, name) in [("ada", "missing"), ("nobody", "pub"), ("bob", "pub")] {
            for action in [Action::Read, Action::Write] {
                let (access, _) = authorize(&db, owner, owner_name, name, action).await.unwrap();
                assert_eq!(access, Access::NotFound, "{owner_name}/{name}");
            }
        }
    }

    #[tokio::test]
    async fn repositories_without_owner_are_not_found() {
        let db = test_db().await;
        let root = TempDir::new();
        let fx = Fixture::new(&db, root.path()).await;
        let mut repo = find_repo(&db, "ada", "pub").await.unwrap().unwrap();
        repo.owner_id = None;
        for who in [None, Some(&fx.owner)] {
            assert_eq!(decide(who, Some(&repo), Action::Read), Access::NotFound);
        }
    }
}

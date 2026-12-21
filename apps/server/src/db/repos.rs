//! Looking up repositories for the code browser pages.

use rip_api::Visibility;
use sqlx::FromRow;

use super::{
    Db,
    models::{Repo, User},
};

/// A repository row with its owner's username.
#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct OwnedRepo {
    #[sqlx(flatten)]
    pub repo: Repo,
    pub owner_username: String,
}

impl OwnedRepo {
    /// Whether `viewer` (`None` for an anonymous visitor) may see this
    /// repository: anyone for a public one, only the owner for a private one.
    pub fn visible_to(&self, viewer: Option<&User>) -> bool {
        match self.repo.visibility {
            Visibility::Public => true,
            Visibility::Private => {
                viewer.is_some_and(|viewer| Some(viewer.id) == self.repo.owner_id)
            }
        }
    }
}

/// The repository `name` of user `owner`, both compared without case like the
/// unique indexes do. Repositories without an owner are never found here.
pub async fn repo_by_owner_and_name(
    db: &Db,
    owner: &str,
    name: &str,
) -> sqlx::Result<Option<OwnedRepo>> {
    sqlx::query_as(
        r#"SELECT repo.*, "user".username AS owner_username
           FROM repo JOIN "user" ON "user".id = repo.owner_id
           WHERE "user".username = ? COLLATE NOCASE AND repo.name = ? COLLATE NOCASE"#,
    )
    .bind(owner)
    .bind(name)
    .fetch_optional(db)
    .await
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;
    use crate::test_util::{test_db, test_user};

    async fn insert(db: &Db, owner: &User, name: &str, visibility: Visibility) -> Repo {
        sqlx::query_as(
            "INSERT INTO repo (owner_id, name, description, visibility, path, created_at)
             VALUES (?, ?, '', ?, ?, ?) RETURNING *",
        )
        .bind(owner.id)
        .bind(name)
        .bind(visibility)
        .bind(format!("/r/{}/{name}.git", owner.username))
        .bind(Utc::now())
        .fetch_one(db)
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn finds_by_owner_and_name_ignoring_case() {
        let db = test_db().await;
        let ada = test_user(&db, "ada").await;
        let repo = insert(&db, &ada, "Site", Visibility::Public).await;

        let found = repo_by_owner_and_name(&db, "ADA", "site")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.repo, repo);
        assert_eq!(found.owner_username, "ada");
        assert!(
            repo_by_owner_and_name(&db, "ada", "other")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            repo_by_owner_and_name(&db, "bob", "Site")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn private_repositories_are_only_visible_to_their_owner() {
        let db = test_db().await;
        let ada = test_user(&db, "ada").await;
        let bob = test_user(&db, "bob").await;
        insert(&db, &ada, "open", Visibility::Public).await;
        insert(&db, &ada, "secret", Visibility::Private).await;

        let open = repo_by_owner_and_name(&db, "ada", "open")
            .await
            .unwrap()
            .unwrap();
        assert!(open.visible_to(None));
        assert!(open.visible_to(Some(&bob)));

        let secret = repo_by_owner_and_name(&db, "ada", "secret")
            .await
            .unwrap()
            .unwrap();
        assert!(secret.visible_to(Some(&ada)));
        assert!(!secret.visible_to(Some(&bob)));
        assert!(!secret.visible_to(None));
    }
}

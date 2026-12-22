//! The access table through the HTTP layer, and real `git clone` / `git push`
//! against a server on a local port.

use std::path::Path;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rip_api::Visibility;
use tower::ServiceExt;

use crate::{
    AppState,
    access::{
        Access, Action,
        matrix::{EXPECTED, Fixture, Who},
    },
    test_util::{TempDir, access_token, set_password, test_db},
};

const ADA_PASSWORD: &str = "ada-password";
const BOB_PASSWORD: &str = "bob-password";

fn app(db: &crate::db::Db, root: &Path) -> Router {
    crate::handlers::router().with_state(AppState {
        db: db.clone(),
        repos_root: root.into(),
        hook_secret: None,
    })
}

fn basic(login: &str, secret: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{login}:{secret}")))
}

fn service(action: Action) -> &'static str {
    match action {
        Action::Read => "git-upload-pack",
        Action::Write => "git-receive-pack",
    }
}

async fn get(app: &Router, uri: &str, authorization: Option<&str>) -> (StatusCode, Option<String>, String) {
    let mut request = Request::get(uri);
    if let Some(authorization) = authorization {
        request = request.header(header::AUTHORIZATION, authorization);
    }
    let response = app.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
    let status = response.status();
    let challenge = response
        .headers()
        .get(header::WWW_AUTHENTICATE)
        .map(|value| value.to_str().unwrap().to_string());
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, challenge, String::from_utf8_lossy(&body).into_owned())
}

/// The status a request gets for `expected`, with or without credentials.
fn expected_status(who: Who, expected: Access) -> StatusCode {
    match (expected, who) {
        (Access::Allow, _) => StatusCode::OK,
        (_, Who::Anonymous) => StatusCode::UNAUTHORIZED,
        (Access::Deny, _) => StatusCode::FORBIDDEN,
        (Access::NotFound, _) => StatusCode::NOT_FOUND,
    }
}

#[tokio::test]
async fn info_refs_follows_the_access_matrix() {
    let db = test_db().await;
    let root = TempDir::new();
    let fx = Fixture::new(&db, root.path()).await;
    set_password(&db, &fx.owner, ADA_PASSWORD).await;
    set_password(&db, &fx.other, BOB_PASSWORD).await;
    let ada_token = access_token(&db, &fx.owner).await;
    let bob_token = access_token(&db, &fx.other).await;
    let app = app(&db, root.path());

    for credential in ["password", "token"] {
        for (who, visibility, action, expected) in EXPECTED {
            let (owner, name) = fx.repo(visibility);
            let uri = format!("/{owner}/{name}.git/info/refs?service={}", service(action));
            let authorization = match (who, credential) {
                (Who::Anonymous, _) => None,
                (Who::Owner, "password") => Some(basic("ada", ADA_PASSWORD)),
                (Who::Owner, _) => Some(basic("ada", &ada_token)),
                (Who::Other, "password") => Some(basic("bob", BOB_PASSWORD)),
                (Who::Other, _) => Some(basic("bob@example.com", &bob_token)),
            };
            let (status, challenge, body) = get(&app, &uri, authorization.as_deref()).await;
            let context = format!("{credential}: {who:?} {visibility:?} {action:?} -> {body}");
            assert_eq!(status, expected_status(who, expected), "{context}");
            assert_eq!(challenge.is_some(), status == StatusCode::UNAUTHORIZED, "{context}");
            if status == StatusCode::OK {
                assert!(body.contains(service(action)), "{context}");
            }
        }
    }
}

#[tokio::test]
async fn wrong_credentials_are_refused() {
    let db = test_db().await;
    let root = TempDir::new();
    let fx = Fixture::new(&db, root.path()).await;
    set_password(&db, &fx.owner, ADA_PASSWORD).await;
    let bob_token = access_token(&db, &fx.other).await;
    let app = app(&db, root.path());
    let fake_token = format!("rip_{}", "x".repeat(40));

    for authorization in [
        basic("ada", "wrong-password"),
        basic("ada", &fake_token),
        // bob's token does not work with ada's name.
        basic("ada", &bob_token),
        basic("nobody", ADA_PASSWORD),
        basic("nobody@example.com", &bob_token),
        "Basic !!!".to_string(),
        "Bearer something".to_string(),
    ] {
        // Even a public repository: bad credentials are never anonymous.
        let (status, challenge, _) = get(
            &app,
            "/ada/pub.git/info/refs?service=git-upload-pack",
            Some(&authorization),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{authorization}");
        assert!(challenge.unwrap().starts_with("Basic"));
    }
}

#[tokio::test]
async fn the_dumb_protocol_is_refused() {
    let db = test_db().await;
    let root = TempDir::new();
    Fixture::new(&db, root.path()).await;
    let app = app(&db, root.path());

    let (status, _, _) = get(&app, "/ada/pub.git/info/refs", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = get(&app, "/ada/pub.git/info/refs?service=git-upload-archive", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for uri in ["/ada/pub.git/HEAD", "/ada/pub.git/objects/info/packs"] {
        let (status, _, _) = get(&app, uri, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }
}

/// Runs git in `dir` with nothing from the user's own configuration.
async fn git(home: &Path, dir: &Path, args: &[&str]) -> std::process::Output {
    tokio::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .await
        .unwrap()
}

async fn git_ok(home: &Path, dir: &Path, args: &[&str]) -> String {
    let output = git(home, dir, args).await;
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

/// The commit `refs/heads/main` points at in the bare repository `path`.
async fn bare_main(home: &Path, path: &str) -> Option<String> {
    let output = git(home, home, &["--git-dir", path, "rev-parse", "--verify", "-q", "refs/heads/main"]).await;
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).unwrap().trim().to_string())
}

/// Clones `url` into `dir`, commits a file and pushes it to `main`. Returns
/// the commit and whether the push worked.
async fn clone_commit_push(home: &Path, work: &Path, url: &str, dir: &str) -> (String, bool) {
    git_ok(home, work, &["clone", "-q", url, dir]).await;
    let clone = work.join(dir);
    std::fs::write(clone.join(format!("{dir}.txt")), dir).unwrap();
    git_ok(home, &clone, &["add", "."]).await;
    git_ok(home, &clone, &["commit", "-q", "-m", dir]).await;
    let head = git_ok(home, &clone, &["rev-parse", "HEAD"]).await;
    let pushed = git(home, &clone, &["push", "-q", "origin", "HEAD:refs/heads/main"]).await;
    (head, pushed.status.success())
}

#[tokio::test(flavor = "multi_thread")]
async fn git_clone_and_push_over_http() {
    let db = test_db().await;
    let root = TempDir::new();
    let fx = Fixture::new(&db, root.path()).await;
    set_password(&db, &fx.owner, ADA_PASSWORD).await;
    set_password(&db, &fx.other, BOB_PASSWORD).await;
    let ada_token = access_token(&db, &fx.owner).await;
    let pub_path = crate::access::find_repo(&db, "ada", "pub").await.unwrap().unwrap().path;
    let priv_path = crate::access::find_repo(&db, "ada", "priv").await.unwrap().unwrap().path;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = app(&db, root.path());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let home = TempDir::new();
    let work = TempDir::new();
    let (home, work) = (home.path(), work.path());
    let url = |credentials: &str, visibility: Visibility| {
        let name = match visibility {
            Visibility::Public => "pub",
            Visibility::Private => "priv",
        };
        format!("http://{credentials}127.0.0.1:{port}/ada/{name}.git")
    };

    // The owner pushes to both, once with the password and once with a token.
    let ada_password = format!("ada:{ADA_PASSWORD}@");
    let (head, pushed) = clone_commit_push(home, work, &url(&ada_password, Visibility::Public), "ada-pub").await;
    assert!(pushed, "ada pushes to pub");
    assert_eq!(bare_main(home, &pub_path).await.as_deref(), Some(head.as_str()));

    let ada_with_token = format!("ada:{ada_token}@");
    let (head, pushed) = clone_commit_push(home, work, &url(&ada_with_token, Visibility::Private), "ada-priv").await;
    assert!(pushed, "ada pushes to priv");
    assert_eq!(bare_main(home, &priv_path).await.as_deref(), Some(head.as_str()));

    // bob can clone the public repository (and sees ada's commit) but not push.
    let before = bare_main(home, &pub_path).await;
    let bob = format!("bob:{BOB_PASSWORD}@");
    let (_, pushed) = clone_commit_push(home, work, &url(&bob, Visibility::Public), "bob-pub").await;
    let fetched = git_ok(home, &work.join("bob-pub"), &["rev-parse", "origin/main"]).await;
    assert_eq!(Some(fetched), before, "bob sees ada's commit");
    assert!(!pushed, "bob must not push to ada's repository");
    assert_eq!(bare_main(home, &pub_path).await, before);

    // Anonymous: the public one clones, the private one does not; nor does bob get it.
    git_ok(home, work, &["clone", "-q", &url("", Visibility::Public), "anon-pub"]).await;
    let fetched = git_ok(home, &work.join("anon-pub"), &["rev-parse", "origin/main"]).await;
    assert_eq!(Some(fetched), before);
    for (credentials, dir) in [("", "anon-priv"), (bob.as_str(), "bob-priv")] {
        let output = git(home, work, &["clone", "-q", &url(credentials, Visibility::Private), dir]).await;
        assert!(!output.status.success(), "{dir} must fail");
        assert!(!work.join(dir).exists());
    }
}

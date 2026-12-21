//! The SSH server against the shared access matrix, in-process with a russh
//! client, and end to end with OpenSSH and git.

use std::{
    path::{Path, PathBuf},
    process::Output,
    sync::Arc,
};

use chrono::Utc;
use rand::{RngCore, rngs::OsRng};
use russh::{
    ChannelMsg,
    client::{self, AuthResult},
    keys::{PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate, ssh_key::private::Ed25519Keypair},
};
use tokio::net::TcpListener;

use super::{
    command::{Outcome, Service, denied_message, not_found_message, plan},
    git_command, load_or_create_host_key, serve,
};
use crate::{
    access::{
        Access, Action,
        matrix::{EXPECTED, Fixture, Who},
    },
    db::{Db, ssh_keys},
    test_util::{TempDir, test_db},
};

fn exec_command(action: Action, owner: &str, name: &str) -> String {
    let program = match action {
        Action::Read => "git-upload-pack",
        Action::Write => "git-receive-pack",
    };
    format!("{program} '/{owner}/{name}.git'")
}

fn random_key() -> PrivateKey {
    let mut seed = [0u8; 32];
    OsRng.fill_bytes(&mut seed);
    PrivateKey::from(Ed25519Keypair::from_seed(&seed))
}

/// Starts the SSH server for `db` on 127.0.0.1 with a fresh host key in `dir`
/// and returns its port.
async fn start_server(db: &Db, dir: &Path) -> u16 {
    let host_key = load_or_create_host_key(&dir.join("host_key")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(serve(db.clone(), listener, host_key));
    port
}

struct TrustAnyHost;

impl client::Handler for TrustAnyHost {
    type Error = russh::Error;

    async fn check_server_key(&mut self, _key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

/// Connects with russh and tries to sign in with `key`.
async fn connect(port: u16, key: &PrivateKey) -> (client::Handle<TrustAnyHost>, bool) {
    let config = Arc::new(client::Config::default());
    let mut handle = client::connect(config, ("127.0.0.1", port), TrustAnyHost).await.unwrap();
    let result = handle
        .authenticate_publickey("git", PrivateKeyWithHashAlg::new(Arc::new(key.clone()), None))
        .await
        .unwrap();
    (handle, matches!(result, AuthResult::Success))
}

/// Runs `command` (exec, or a shell when `None`) and collects stderr and the exit status.
async fn run_remote(handle: &client::Handle<TrustAnyHost>, command: Option<&str>) -> (String, Option<u32>) {
    let mut channel = handle.channel_open_session().await.unwrap();
    match command {
        Some(command) => channel.exec(true, command).await.unwrap(),
        None => channel.request_shell(true).await.unwrap(),
    }
    channel.eof().await.unwrap();
    let mut stderr = Vec::new();
    let mut status = None;
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::ExtendedData { data, ext: 1 } => stderr.extend_from_slice(&data),
            ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
            _ => {}
        }
    }
    (String::from_utf8_lossy(&stderr).into_owned(), status)
}

#[tokio::test]
async fn exec_follows_the_access_matrix() {
    let db = test_db().await;
    let root = TempDir::new();
    let fx = Fixture::new(&db, root.path()).await;
    let port = start_server(&db, root.path()).await;

    for (who, visibility, action, expected) in EXPECTED {
        let (owner, name) = fx.repo(visibility);
        let context = format!("{who:?} {visibility:?} {action:?}");

        let Some(user) = fx.user(who) else {
            // No anonymous SSH: a key nobody registered does not get past
            // authentication, whatever the repository.
            assert_eq!(who, Who::Anonymous);
            let (_handle, signed_in) = connect(port, &random_key()).await;
            assert!(!signed_in, "{context}: an unregistered key signed in");
            continue;
        };

        let command = exec_command(action, owner, name);
        let outcome = plan(&db, user, command.as_bytes()).await.unwrap();
        let service = match action {
            Action::Read => Service::UploadPack,
            Action::Write => Service::ReceivePack,
        };
        match expected {
            Access::Allow => {
                let Outcome::Run { service: run, repo } = outcome else {
                    panic!("{context}: expected git to run, got {outcome:?}");
                };
                assert_eq!(run, service, "{context}");
                assert_eq!(repo.name, name, "{context}");
                // And git does run there: it advertises the refs, and a
                // flush packet ("want nothing") ends it cleanly.
                let mut child = git_command(run, Path::new(&repo.path), None).spawn().unwrap();
                let mut stdin = child.stdin.take().unwrap();
                tokio::io::AsyncWriteExt::write_all(&mut stdin, b"0000").await.unwrap();
                drop(stdin);
                let output = child.wait_with_output().await.unwrap();
                assert!(output.status.success(), "{context}: {output:?}");
                assert!(!output.stdout.is_empty(), "{context}");
            }
            Access::Deny => assert_eq!(
                outcome,
                Outcome::Refuse(denied_message(service, owner, name)),
                "{context}"
            ),
            Access::NotFound => assert_eq!(
                outcome,
                Outcome::Refuse(not_found_message(owner, name)),
                "{context}"
            ),
        }
    }
    // The texts the matrix maps to.
    assert_eq!(denied_message(Service::ReceivePack, "ada", "pub"), "ERROR: You may not push to ada/pub");
    assert_eq!(not_found_message("ada", "priv"), "ERROR: Repository ada/priv not found");
}

#[tokio::test]
async fn private_and_missing_repositories_look_the_same() {
    let db = test_db().await;
    let root = TempDir::new();
    let fx = Fixture::new(&db, root.path()).await;
    for action in [Action::Read, Action::Write] {
        let hidden = plan(&db, &fx.other, exec_command(action, "ada", "priv").as_bytes()).await.unwrap();
        let missing = plan(&db, &fx.other, exec_command(action, "ada", "nope").as_bytes()).await.unwrap();
        assert_eq!(hidden, Outcome::Refuse(not_found_message("ada", "priv")));
        assert_eq!(missing, Outcome::Refuse(not_found_message("ada", "nope")));
    }
}

#[tokio::test]
async fn signed_in_users_get_no_shell_or_other_commands() {
    let db = test_db().await;
    let root = TempDir::new();
    let fx = Fixture::new(&db, root.path()).await;
    let port = start_server(&db, root.path()).await;

    let key = random_key();
    let line = key.public_key().to_openssh().unwrap();
    let stored = ssh_keys::add_key(&db, fx.owner.id, "test", &line, Utc::now()).await.unwrap();
    assert_eq!(stored.last_used_at, None);

    let (handle, signed_in) = connect(port, &key).await;
    assert!(signed_in);
    let keys = ssh_keys::keys_of_user(&db, fx.owner.id).await.unwrap();
    assert!(keys[0].last_used_at.is_some(), "signing in records the key's use");

    let (stderr, status) = run_remote(&handle, None).await;
    assert_eq!(status, Some(1));
    assert!(stderr.contains("Hi ada!") && stderr.contains("does not provide shell access"), "{stderr}");

    for command in ["ls -la", "git-upload-pack 'ada/pub.git'; rm -rf /", "git-upload-archive 'ada/pub.git'"] {
        let (stderr, status) = run_remote(&handle, Some(command)).await;
        assert_eq!(status, Some(1), "{command}");
        assert!(stderr.starts_with("ERROR: "), "{command}: {stderr}");
    }
}

#[test]
fn the_host_key_is_generated_once_and_private() {
    let dir = TempDir::new();
    let path = dir.path().join("keys/host");
    let first = load_or_create_host_key(&path).unwrap();
    let again = load_or_create_host_key(&path).unwrap();
    assert_eq!(first.public_key(), again.public_key());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    std::fs::write(dir.path().join("garbage"), "not a key").unwrap();
    assert!(load_or_create_host_key(&dir.path().join("garbage")).is_err());
}

// ---------------------------------------------------------------------------
// End to end with OpenSSH and git
// ---------------------------------------------------------------------------

fn available(program: &str, arg: &str) -> bool {
    std::process::Command::new(program)
        .arg(arg)
        .output()
        .is_ok()
}

/// Runs git in `cwd` as the holder of `key`, isolated from the user's
/// configuration and SSH agent.
async fn git(home: &Path, key: &Path, port: u16, cwd: &Path, args: &[&str]) -> Output {
    let ssh = format!(
        "ssh -F /dev/null -i {} -p {port} -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
         -o IdentitiesOnly=yes -o BatchMode=yes -o LogLevel=ERROR",
        key.display()
    );
    tokio::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_SSH_COMMAND", ssh)
        .env("GIT_AUTHOR_NAME", "Ada")
        .env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .env("GIT_COMMITTER_NAME", "Ada")
        .env("GIT_COMMITTER_EMAIL", "ada@example.com")
        .env_remove("SSH_AUTH_SOCK")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .await
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn keygen(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    let status = std::process::Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C"])
        .arg(format!("{name}@test"))
        .arg("-f")
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    path
}

async fn rev_parse(git_dir: &str, rev: &str) -> String {
    let output = tokio::process::Command::new("git")
        .args(["--git-dir", git_dir, "rev-parse", rev])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "rev-parse {rev} in {git_dir}: {}", stderr(&output));
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clone_and_push_over_ssh() {
    if !available("ssh", "-V") || !available("ssh-keygen", "-?") || !available("git", "--version") {
        eprintln!("skipping clone_and_push_over_ssh: ssh, ssh-keygen or git is not installed");
        return;
    }

    let db = test_db().await;
    let tmp = TempDir::new();
    let root = tmp.path().join("repos");
    let fx = Fixture::new(&db, &root).await;
    let port = start_server(&db, tmp.path()).await;

    let home = tmp.path().join("home");
    let keys = tmp.path().join("keys");
    let work = tmp.path().join("work");
    for dir in [&home, &keys, &work] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let ada = keygen(&keys, "ada");
    let bob = keygen(&keys, "bob");
    let eve = keygen(&keys, "eve");
    for (user, key) in [(&fx.owner, &ada), (&fx.other, &bob)] {
        let line = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        ssh_keys::add_key(&db, user.id, "", &line, Utc::now()).await.unwrap();
    }
    let url = |repo: &str| format!("ssh://git@127.0.0.1:{port}/ada/{repo}.git");

    // The owner clones and pushes both repositories.
    for repo in ["pub", "priv"] {
        let dir = format!("ada-{repo}");
        let out = git(&home, &ada, port, &work, &["clone", &url(repo), &dir]).await;
        assert!(out.status.success(), "ada clone {repo}: {}", stderr(&out));
        let checkout = work.join(&dir);
        std::fs::write(checkout.join("README"), format!("hello from {repo}\n")).unwrap();
        for args in [&["add", "README"][..], &["commit", "-q", "-m", "first"][..]] {
            let out = git(&home, &ada, port, &checkout, args).await;
            assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        }
        let out = git(&home, &ada, port, &checkout, &["push", "origin", "HEAD:refs/heads/main"]).await;
        assert!(out.status.success(), "ada push {repo}: {}", stderr(&out));

        // The commit landed in the bare repository on the server.
        let (access, stored) =
            crate::access::authorize(&db, Some(&fx.owner), "ada", repo, Action::Read).await.unwrap();
        assert_eq!(access, Access::Allow);
        let local = rev_parse(checkout.join(".git").to_str().unwrap(), "HEAD").await;
        assert_eq!(rev_parse(&stored.unwrap().path, "refs/heads/main").await, local, "{repo}");
    }

    // Bob can clone the public one, also with the scp-like address...
    let out = git(&home, &bob, port, &work, &["clone", "-b", "main", "git@127.0.0.1:ada/pub.git", "bob-pub"]).await;
    assert!(out.status.success(), "bob clone pub: {}", stderr(&out));
    assert_eq!(
        std::fs::read_to_string(work.join("bob-pub/README")).unwrap(),
        "hello from pub\n"
    );

    // ...but not push to it,
    let checkout = work.join("bob-pub");
    std::fs::write(checkout.join("README"), "bob was here\n").unwrap();
    let out = git(&home, &bob, port, &checkout, &["commit", "-q", "-am", "bob"]).await;
    assert!(out.status.success(), "{}", stderr(&out));
    let out = git(&home, &bob, port, &checkout, &["push", "origin", "HEAD:refs/heads/main"]).await;
    assert!(!out.status.success(), "bob pushed to ada/pub");
    assert!(stderr(&out).contains("ERROR: You may not push to ada/pub"), "{}", stderr(&out));

    // ...and the private one does not exist for him, like a missing one.
    for repo in ["priv", "missing"] {
        let out = git(&home, &bob, port, &work, &["clone", &url(repo), &format!("bob-{repo}")]).await;
        assert!(!out.status.success(), "bob cloned ada/{repo}");
        assert!(
            stderr(&out).contains(&format!("ERROR: Repository ada/{repo} not found")),
            "{}",
            stderr(&out)
        );
    }

    // A key nobody registered gets nothing.
    let out = git(&home, &eve, port, &work, &["clone", &url("pub"), "eve-pub"]).await;
    assert!(!out.status.success(), "an unregistered key cloned ada/pub");
    assert!(stderr(&out).contains("Permission denied"), "{}", stderr(&out));

    // Bob's push changed nothing.
    let (_, stored) = crate::access::authorize(&db, None, "ada", "pub", Action::Read).await.unwrap();
    let ada_head = rev_parse(work.join("ada-pub/.git").to_str().unwrap(), "HEAD").await;
    assert_eq!(rev_parse(&stored.unwrap().path, "refs/heads/main").await, ada_head);
}

//! The built-in SSH server for git: `git clone ssh://git@host:2222/owner/name.git`.
//!
//! - Only public key authentication, and only for keys registered to a user
//!   (`db::ssh_keys`, managed at `/settings/keys`). The key decides who the
//!   user is; the SSH user name is ignored (conventionally `git`). There is
//!   no anonymous SSH access.
//! - Only `exec` of `git-upload-pack` / `git-receive-pack` (see
//!   [`command::parse_command`]). Shells, ptys, subsystems, forwarding and
//!   every other command are refused with a message on stderr and status 1.
//! - Every command goes through [`crate::access::authorize`] via
//!   [`command::plan`]; git runs on the path of the repository authorize
//!   returned.
//!
//! Channel data is piped to git's stdin, git's stdout back as channel data
//! and its stderr as extended data; then the server sends EOF, git's exit
//! status, and closes the channel.

pub mod command;
mod flow;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    io,
    path::Path,
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use anyhow::Context;
use chrono::Utc;
use rand::{RngCore, rngs::OsRng};
use russh::{
    Channel, ChannelId,
    keys::{PrivateKey, PublicKey, ssh_key::{LineEnding, private::Ed25519Keypair}},
    server::{
        self, Auth, ChannelOpenHandle, Config, Handle, Msg, PublicKeyOffer, Server as _, Session,
        VerifiedPublicKey,
    },
    MethodKind, MethodSet,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    process::Command,
};

use self::{
    command::{Outcome, Service},
    flow::{Flow, StdinSender},
};
use crate::db::{Db, models::User, ssh_keys};

/// Loads the host key at `path`, or generates an ed25519 key and saves it
/// there (mode 0600, creating parent directories) when the file does not exist.
pub fn load_or_create_host_key(path: &Path) -> anyhow::Result<PrivateKey> {
    match std::fs::read_to_string(path) {
        Ok(pem) => PrivateKey::from_openssh(pem)
            .with_context(|| format!("reading SSH host key {}", path.display())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let mut seed = [0u8; 32];
            OsRng.fill_bytes(&mut seed);
            let key = PrivateKey::from(Ed25519Keypair::from_seed(&seed));
            let pem = key.to_openssh(LineEnding::LF).context("encoding SSH host key")?;
            if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
            }
            write_private(path, pem.as_bytes())
                .with_context(|| format!("saving SSH host key {}", path.display()))?;
            tracing::info!("generated SSH host key {}", path.display());
            Ok(key)
        }
        Err(err) => Err(err).with_context(|| format!("reading SSH host key {}", path.display())),
    }
}

/// Creates `path` (failing if it exists) readable only by its owner.
fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(contents)
}

/// The server configuration: `host_key`, public key authentication only.
pub fn config(host_key: PrivateKey) -> Config {
    Config {
        server_id: russh::SshId::Standard("SSH-2.0-rip_git".into()),
        methods: MethodSet::from(&[MethodKind::PublicKey][..]),
        keys: vec![host_key],
        auth_rejection_time: Duration::from_millis(500),
        // OpenSSH probes with "none" first; refusing that needs no delay.
        auth_rejection_time_initial: Some(Duration::ZERO),
        inactivity_timeout: Some(Duration::from_secs(600)),
        max_auth_attempts: 6,
        ..Default::default()
    }
}

/// Serves git over SSH on `listener` until the listener fails.
pub async fn serve(db: Db, listener: TcpListener, host_key: PrivateKey) -> io::Result<()> {
    let config = Arc::new(config(host_key));
    GitSsh { db }.run_on_socket(config, &listener).await
}

/// Hands every connection its own [`Connection`].
struct GitSsh {
    db: Db,
}

impl server::Server for GitSsh {
    type Handler = Connection;

    fn new_client(&mut self, _peer: Option<std::net::SocketAddr>) -> Connection {
        Connection::new(self.db.clone())
    }

    fn handle_session_error(&mut self, error: anyhow::Error) {
        tracing::debug!("ssh session ended with an error: {error:#}");
    }
}

/// One SSH connection: who signed in, and its session channels.
pub struct Connection {
    db: Db,
    /// Set once a registered key signed in.
    user: Option<User>,
    channels: HashMap<ChannelId, ChannelState>,
}

#[derive(Default)]
struct ChannelState {
    /// `GIT_PROTOCOL` from an `env` request, handed on to git.
    git_protocol: Option<String>,
    /// Whether an exec (or shell) request was already answered.
    started: bool,
    /// Feeds git's stdin; dropped on EOF from the client, which closes it.
    stdin: Option<StdinSender>,
}

impl Connection {
    pub fn new(db: Db) -> Self {
        Self { db, user: None, channels: HashMap::new() }
    }

    /// The user a registered key belongs to; `None` for an unknown key.
    pub async fn user_for_key(&self, key: &PublicKey) -> sqlx::Result<Option<User>> {
        ssh_keys::user_for_fingerprint(&self.db, &ssh_keys::fingerprint(key)).await
    }

    /// Writes `message` to the channel's stderr, exits with status 1 and closes it.
    fn refuse(session: &mut Session, channel: ChannelId, message: &str) -> Result<(), russh::Error> {
        session.extended_data(channel, 1, format!("{message}\n").into_bytes())?;
        session.eof(channel)?;
        session.exit_status_request(channel, 1)?;
        session.close(channel)
    }
}

impl server::Handler for Connection {
    type Error = anyhow::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::reject())
    }

    async fn auth_password(&mut self, _user: &str, _password: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::reject())
    }

    async fn auth_publickey_offered(
        &mut self,
        _user: &str,
        offer: PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        // Spares the client a signature for a key that would be refused anyway.
        Ok(match self.user_for_key(offer.public_key).await? {
            Some(_) => Auth::Accept,
            None => Auth::reject(),
        })
    }

    async fn auth_publickey(
        &mut self,
        _user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let Some(user) = self.user_for_key(key.public_key).await? else {
            return Ok(Auth::reject());
        };
        ssh_keys::record_use(&self.db, &ssh_keys::fingerprint(key.public_key), Utc::now()).await?;
        self.user = Some(user);
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        // Everything for the channel arrives through the handler methods
        // below, so the `Channel` itself is not kept.
        self.channels.insert(channel.id(), ChannelState::default());
        reply.accept().await;
        Ok(())
    }

    async fn env_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        value: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        // Only GIT_PROTOCOL (`version=2`) is passed on, and only a value
        // that looks like one.
        let ok = name == "GIT_PROTOCOL"
            && value.len() <= 256
            && value.chars().all(|c| c.is_ascii_alphanumeric() || "=:._-".contains(c));
        match self.channels.get_mut(&channel) {
            Some(state) if ok && !state.started => {
                state.git_protocol = Some(value.to_string());
                session.channel_success(channel)?;
            }
            _ => session.channel_failure(channel)?,
        }
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _col_width: u32,
        _row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)?;
        Ok(())
    }

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        let Some(state) = self.channels.get_mut(&channel).filter(|state| !state.started) else {
            session.channel_failure(channel)?;
            return Ok(());
        };
        state.started = true;
        let name = self.user.as_ref().map_or("there", |user| user.username.as_str());
        session.channel_success(channel)?;
        Self::refuse(
            session,
            channel,
            &format!(
                "Hi {name}! You've successfully authenticated, but rip_git does not provide shell access."
            ),
        )?;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        _name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)?;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some(state) = self.channels.get_mut(&channel).filter(|state| !state.started) else {
            session.channel_failure(channel)?;
            return Ok(());
        };
        state.started = true;
        let git_protocol = state.git_protocol.clone();
        session.channel_success(channel)?;

        // Authentication only succeeds with a user, so this is always set.
        let Some(user) = self.user.as_ref() else {
            Self::refuse(session, channel, "ERROR: Not signed in")?;
            return Ok(());
        };
        let outcome = match command::plan(&self.db, user, data).await {
            Ok(outcome) => outcome,
            Err(err) => {
                tracing::error!("ssh: {err}");
                Outcome::Refuse("ERROR: Internal server error".into())
            }
        };
        let (service, repo) = match outcome {
            Outcome::Run { service, repo } => (service, repo),
            Outcome::Refuse(message) => {
                Self::refuse(session, channel, &message)?;
                return Ok(());
            }
        };

        let mut command = git_command(service, Path::new(&repo.path), git_protocol.as_deref());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) => {
                tracing::error!("ssh: starting git {}: {err}", service.subcommand());
                Self::refuse(session, channel, "ERROR: Internal server error")?;
                return Ok(());
            }
        };
        tracing::info!("ssh: {} git {} {}", user.username, service.subcommand(), repo.path);

        let (stdin_tx, mut stdin_rx, flow) = flow::channel();
        state.stdin = Some(stdin_tx);
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let handle = session.handle();
        let pushed = (service == Service::ReceivePack).then(|| repo.path.clone());

        tokio::spawn(async move {
            // Ends when the client sends EOF (the sender is dropped) or git
            // stops reading; dropping `stdin` closes git's end.
            while let Some(chunk) = stdin_rx.recv().await {
                if stdin.write_all(&chunk).await.is_err() {
                    break;
                }
                stdin_rx.written(chunk.len());
            }
        });
        tokio::spawn(async move {
            let (out, err) = tokio::join!(
                pump(stdout, &handle, channel, None, &flow),
                pump(stderr, &handle, channel, Some(1), &flow),
            );
            if let Err(error) = out.and(err) {
                tracing::debug!("ssh: copying git output: {error}");
            }
            let status = match child.wait().await {
                Ok(status) => status.code().unwrap_or(1) as u32,
                Err(error) => {
                    tracing::error!("ssh: waiting for git: {error}");
                    1
                }
            };
            if let Some(repo) = pushed {
                crate::repos::ensure_head(Path::new(&repo)).await;
            }
            let _ = handle.eof(channel).await;
            let _ = handle.exit_status_request(channel, status).await;
            let _ = handle.close(channel).await;
        });
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        if let Some(stdin) = self.channels.get(&channel).and_then(|state| state.stdin.as_ref()) {
            // Waits while git is behind, which makes the client wait too.
            stdin.send(data.to_vec()).await?;
        }
        Ok(())
    }

    async fn channel_eof(&mut self, channel: ChannelId, _session: &mut Session) -> Result<(), Self::Error> {
        if let Some(state) = self.channels.get_mut(&channel) {
            state.stdin = None;
        }
        Ok(())
    }

    async fn channel_close(&mut self, channel: ChannelId, _session: &mut Session) -> Result<(), Self::Error> {
        self.channels.remove(&channel);
        Ok(())
    }
}

/// `git upload-pack <repo>` or `git receive-pack <repo>` with piped stdio,
/// without any `GIT_DIR` / `GIT_WORK_TREE` the server was started with, and
/// with the client's `GIT_PROTOCOL` if it sent one.
fn git_command(service: Service, repo: &Path, git_protocol: Option<&str>) -> Command {
    let mut command = Command::new("git");
    command
        .arg(service.subcommand())
        .arg(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_PROTOCOL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(protocol) = git_protocol {
        command.env("GIT_PROTOCOL", protocol);
    }
    command
}

/// Copies `from` to the channel: as data, or as extended data of type `ext`.
async fn pump(
    mut from: impl AsyncRead + Unpin,
    handle: &Handle,
    channel: ChannelId,
    ext: Option<u32>,
    flow: &Flow,
) -> io::Result<()> {
    let mut buf = vec![0u8; 32 * 1024];
    loop {
        let n = from.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        let chunk = buf[..n].to_vec();
        // The session loop has to be free to take this.
        let waiting = flow.output_waiting();
        let sent = match ext {
            None => handle.data(channel, chunk).await,
            Some(ext) => handle.extended_data(channel, ext, chunk).await,
        };
        drop(waiting);
        if sent.is_err() {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "ssh channel closed"));
        }
    }
}

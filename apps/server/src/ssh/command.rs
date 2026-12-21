//! What an SSH client may run: the two git commands, parsed strictly, and the
//! decision whether the signed-in user may run them on that repository.
//!
//! Everything here works without a network, so the tests can run the whole
//! access matrix through [`plan`].

use std::fmt;

use crate::{
    access::{self, Access, Action},
    db::{
        Db,
        models::{Repo, User},
    },
};

/// The git program a client asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    /// `git-upload-pack`: fetch and clone.
    UploadPack,
    /// `git-receive-pack`: push.
    ReceivePack,
}

impl Service {
    /// What the service does to the repository, for [`access::authorize`].
    pub fn action(self) -> Action {
        match self {
            Service::UploadPack => Action::Read,
            Service::ReceivePack => Action::Write,
        }
    }

    /// The `git` subcommand that serves it.
    pub fn subcommand(self) -> &'static str {
        match self {
            Service::UploadPack => "upload-pack",
            Service::ReceivePack => "receive-pack",
        }
    }
}

/// A command that passed [`parse_command`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitCommand {
    pub service: Service,
    pub owner: String,
    /// Without the `.git` suffix.
    pub name: String,
}

/// Why [`parse_command`] refused a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Not `git-upload-pack` or `git-receive-pack`.
    UnknownCommand,
    /// The right command, but the argument is not one quoted `owner/name.git`.
    BadPath,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::UnknownCommand => f.write_str(
                "ERROR: Unsupported command. This server only runs git-upload-pack and \
                 git-receive-pack; use it as a git remote, for example \
                 git clone ssh://git@host:port/owner/name.git",
            ),
            ParseError::BadPath => f.write_str(
                "ERROR: Invalid repository path. Use owner/name.git, for example \
                 git clone ssh://git@host:port/owner/name.git",
            ),
        }
    }
}

/// Parses the command line git sends over SSH:
///
/// - `git-upload-pack '<path>'` or `git-receive-pack '<path>'`, or the same
///   with a space (`git upload-pack '<path>'`);
/// - `<path>` is `owner/name`, optionally with a leading `/` and a `.git`
///   suffix, quoted the way git quotes it: inside `'...'`, with `'` written
///   as `'\''` and `!` as `'\!'`.
///
/// Nothing else is accepted: no unquoted or doubly quoted paths, no extra
/// arguments, no trailing text, no `..` or other path segments.
pub fn parse_command(command: &str) -> Result<GitCommand, ParseError> {
    let (service, rest) = if let Some(rest) = strip_any(command, &["git-upload-pack ", "git upload-pack "]) {
        (Service::UploadPack, rest)
    } else if let Some(rest) = strip_any(command, &["git-receive-pack ", "git receive-pack "]) {
        (Service::ReceivePack, rest)
    } else {
        return Err(ParseError::UnknownCommand);
    };

    let path = unquote(rest).ok_or(ParseError::BadPath)?;
    let path = path.strip_prefix('/').unwrap_or(&path);
    let (owner, name) = path.split_once('/').ok_or(ParseError::BadPath)?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    if !valid_segment(owner) || !valid_segment(name) {
        return Err(ParseError::BadPath);
    }
    Ok(GitCommand {
        service,
        owner: owner.to_string(),
        name: name.to_string(),
    })
}

fn strip_any<'a>(s: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|prefix| s.strip_prefix(prefix))
}

/// Undoes git's `sq_quote_buf`: one or more `'...'` runs, joined by `\'` or
/// `\!`. `None` for anything else, including trailing text.
fn unquote(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = s;
    loop {
        let inner = rest.strip_prefix('\'')?;
        let end = inner.find('\'')?;
        out.push_str(&inner[..end]);
        rest = &inner[end + 1..];
        if rest.is_empty() {
            return Some(out);
        }
        let escaped = rest.strip_prefix('\\')?;
        let c = escaped.chars().next()?;
        if c != '\'' && c != '!' {
            return None;
        }
        out.push(c);
        rest = &escaped[1..];
    }
}

/// A user or repository name: letters, digits, `-`, `_` and `.`, not
/// starting with `.` (so never `.` or `..`).
fn valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 100
        && !segment.starts_with('.')
        && segment
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// What to do with an exec request.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Run `git <service.subcommand()> <repo.path>`.
    Run { service: Service, repo: Repo },
    /// Write the message (with a newline) to stderr and exit with status 1.
    Refuse(String),
}

/// Parses `command` and asks [`access::authorize`] whether `user` may run it.
///
/// - [`Access::Allow`] → [`Outcome::Run`] with the repository authorize
///   returned, never a path built from the command;
/// - [`Access::Deny`] → `ERROR: You may not push to owner/name` (or `read`);
/// - [`Access::NotFound`] → `ERROR: Repository owner/name not found`, the same
///   for a missing and a hidden private repository.
pub async fn plan(db: &Db, user: &User, command: &[u8]) -> sqlx::Result<Outcome> {
    let parsed = match std::str::from_utf8(command)
        .map_err(|_| ParseError::UnknownCommand)
        .and_then(parse_command)
    {
        Ok(parsed) => parsed,
        Err(err) => return Ok(Outcome::Refuse(err.to_string())),
    };
    let GitCommand { service, owner, name } = parsed;
    let (access, repo) =
        access::authorize(db, Some(user), &owner, &name, service.action()).await?;
    Ok(match (access, repo) {
        (Access::Allow, Some(repo)) => Outcome::Run { service, repo },
        (Access::Deny, _) => Outcome::Refuse(denied_message(service, &owner, &name)),
        _ => Outcome::Refuse(not_found_message(&owner, &name)),
    })
}

pub fn denied_message(service: Service, owner: &str, name: &str) -> String {
    let verb = match service {
        Service::UploadPack => "read",
        Service::ReceivePack => "push to",
    };
    format!("ERROR: You may not {verb} {owner}/{name}")
}

pub fn not_found_message(owner: &str, name: &str) -> String {
    format!("ERROR: Repository {owner}/{name} not found")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(service: Service, owner: &str, name: &str) -> Result<GitCommand, ParseError> {
        Ok(GitCommand { service, owner: owner.into(), name: name.into() })
    }

    #[test]
    fn accepts_what_git_sends() {
        use Service::*;
        for (command, expected) in [
            ("git-upload-pack 'ada/pub.git'", ok(UploadPack, "ada", "pub")),
            ("git-upload-pack '/ada/pub.git'", ok(UploadPack, "ada", "pub")),
            ("git-upload-pack 'ada/pub'", ok(UploadPack, "ada", "pub")),
            ("git upload-pack 'ada/pub.git'", ok(UploadPack, "ada", "pub")),
            ("git-receive-pack 'ada/pub.git'", ok(ReceivePack, "ada", "pub")),
            ("git receive-pack '/ada/my.site.git'", ok(ReceivePack, "ada", "my.site")),
            ("git-upload-pack 'ada/'\\''x.git'", Err(ParseError::BadPath)),
            ("git-upload-pack 'ada/'\\!'x.git'", Err(ParseError::BadPath)),
            ("git-upload-pack 'a''da/x.git'", Err(ParseError::BadPath)),
        ] {
            assert_eq!(parse_command(command), expected, "{command}");
        }
        // The escapes themselves decode.
        assert_eq!(unquote("'a'\\''b'\\!'c'").as_deref(), Some("a'b!c"));
    }

    #[test]
    fn refuses_everything_else() {
        for command in [
            "",
            "ls",
            "sh",
            "bash -c 'git-upload-pack ada/pub.git'",
            "git-upload-archive 'ada/pub.git'",
            "git-upload-pack",
            "git  upload-pack 'ada/pub.git'",
            "git-upload-packx 'ada/pub.git'",
            "GIT-UPLOAD-PACK 'ada/pub.git'",
            "scp -t /tmp",
        ] {
            assert_eq!(parse_command(command), Err(ParseError::UnknownCommand), "{command:?}");
        }
        for command in [
            "git-upload-pack 'a/b.git'; rm -rf /",
            "git-upload-pack 'a/b.git' && rm -rf /",
            "git-upload-pack 'a/b.git' 'c/d.git'",
            "git-upload-pack 'a/b.git'\n",
            "git-upload-pack ada/pub.git",
            "git-upload-pack \"ada/pub.git\"",
            "git-upload-pack 'ada/pub.git",
            "git-upload-pack ",
            "git-upload-pack ''",
            "git-upload-pack 'pub.git'",
            "git-upload-pack '../ada/pub.git'",
            "git-upload-pack 'ada/../bob/x.git'",
            "git-upload-pack 'ada/..'",
            "git-upload-pack 'ada/.git'",
            "git-upload-pack '~ada/pub.git'",
            "git-upload-pack 'ada/pub.git/'",
            "git-upload-pack '//ada/pub.git'",
            "git-upload-pack 'ada/sub/pub.git'",
            "git-upload-pack 'ada/$(id).git'",
            "git-upload-pack 'ada/pub.git'\\",
            "git-upload-pack 'ada/pub.git'\\x",
            "git-receive-pack '/srv/repos/ada/pub.git'",
        ] {
            assert_eq!(parse_command(command), Err(ParseError::BadPath), "{command:?}");
        }
    }
}

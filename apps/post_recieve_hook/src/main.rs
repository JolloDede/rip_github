//! Git `post-receive` hook: sends every newly pushed commit to the server.
//!
//! Git runs it inside the bare repository after the refs are updated and
//! writes one line per updated ref to stdin: `<old-sha> <new-sha> <ref-name>`.
//! The push has already succeeded at that point, so errors are printed (the
//! pusher sees them as `remote:` lines) and never fail the hook.

use std::{env, io::stdin, process::Command, time::Duration};

use chrono::DateTime;
use rip_api::{COMMITS_ROUTE, HOOK_SECRET_ENV, NewCommit, api_url, hook_secret, server_url};
use ureq::Agent;

/// The sha git uses for "no commit": a new ref has it as old, a deleted ref as new.
const ZERO_SHA: &str = "0000000000000000000000000000000000000000";

/// Keeps a push from hanging when the server is down.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

fn main() {
    let url = api_url(&server_url(), COMMITS_ROUTE);
    let Some(secret) = hook_secret() else {
        return eprintln!(
            "rip hook: {HOOK_SECRET_ENV} is not set, so no commits were sent to the server"
        );
    };
    let authorization = format!("Bearer {secret}");
    let repo_path = match env::current_dir() {
        Ok(dir) => dir.canonicalize().unwrap_or(dir).display().to_string(),
        Err(err) => return eprintln!("rip hook: cannot read the repository path: {err}"),
    };
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build()
        .into();

    for line in stdin().lines() {
        let line = match line {
            Ok(line) => line,
            Err(err) => return eprintln!("rip hook: cannot read stdin: {err}"),
        };
        let Some((old, new, ref_name)) = parse_ref_update(&line) else {
            eprintln!("rip hook: unexpected input line: {line}");
            continue;
        };
        if new == ZERO_SHA {
            // The ref was deleted, there is nothing new to record.
            continue;
        }

        let hashes = match new_commits(old, new) {
            Ok(hashes) => hashes,
            Err(err) => {
                eprintln!("rip hook: cannot list commits for {ref_name}: {err}");
                continue;
            }
        };
        for hash in hashes {
            let sent = read_commit(&hash, &repo_path, ref_name).and_then(|commit| {
                agent
                    .post(&url)
                    .header("Authorization", &authorization)
                    .send_json(&commit)
                    .map(|_| ())
                    .map_err(|err| err.to_string())
            });
            if let Err(err) = sent {
                eprintln!("rip hook: could not send commit {hash} to {url}: {err}");
            }
        }
    }
}

/// Splits a stdin line into `(old, new, ref_name)`.
fn parse_ref_update(line: &str) -> Option<(&str, &str, &str)> {
    let mut parts = line.split_whitespace();
    let update = (parts.next()?, parts.next()?, parts.next()?);
    parts.next().is_none().then_some(update)
}

/// The commits the push added to a ref, oldest first. For a new ref that is
/// its whole history; the server can skip hashes it already has.
fn new_commits(old: &str, new: &str) -> Result<Vec<String>, String> {
    let range = if old == ZERO_SHA {
        new.to_string()
    } else {
        format!("{old}..{new}")
    };
    let output = git(&["rev-list", "--reverse", &range])?;
    Ok(output.lines().map(str::to_string).collect())
}

fn read_commit(hash: &str, repo_path: &str, ref_name: &str) -> Result<NewCommit, String> {
    // NUL separated, so a message with any characters in it still splits cleanly.
    let output = git(&["show", "-s", "--format=%H%x00%an%x00%ae%x00%aI%x00%B", hash])?;
    let fields: Vec<&str> = output.splitn(5, '\0').collect();
    let [hash_id, author_name, author_email, date, message] = fields[..] else {
        return Err(format!("unexpected git show output for {hash}"));
    };
    let timestamp = DateTime::parse_from_rfc3339(date)
        .map_err(|err| format!("bad author date {date:?}: {err}"))?
        .to_utc();

    Ok(NewCommit {
        repo_path: repo_path.to_string(),
        hash_id: hash_id.to_string(),
        author_name: author_name.to_string(),
        author_email: author_email.to_string(),
        message: message.trim_end().to_string(),
        timestamp,
        ref_name: ref_name.to_string(),
    })
}

fn git(args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .output()
        .map_err(|err| format!("cannot run git: {err}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    String::from_utf8(output.stdout).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_ref_update_line() {
        let line = format!("{ZERO_SHA} 0545934ee7c995916b90433cf1018178f1035249 refs/heads/main");
        assert_eq!(
            parse_ref_update(&line),
            Some((
                ZERO_SHA,
                "0545934ee7c995916b90433cf1018178f1035249",
                "refs/heads/main"
            ))
        );
    }

    #[test]
    fn rejects_malformed_lines() {
        assert_eq!(parse_ref_update("abc refs/heads/main"), None);
        assert_eq!(parse_ref_update("a b c d"), None);
    }
}

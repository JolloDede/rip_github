//! Git `post-receive` hook: sends every newly pushed commit to the server, many
//! per request.
//!
//! Git runs it inside the bare repository after the refs are updated and
//! writes one line per updated ref to stdin: `<old-sha> <new-sha> <ref-name>`.
//! The push has already succeeded at that point, so errors are printed (the
//! pusher sees them as `remote:` lines) and never fail the hook.

use std::{env, io::stdin, process::Command, time::Duration};

use chrono::DateTime;
use rip_api::{COMMITS_BATCH_ROUTE, HOOK_SECRET_ENV, NewCommit, api_url, hook_secret, server_url};
use ureq::Agent;

/// The sha git uses for "no commit": a new ref has it as old, a deleted ref as new.
const ZERO_SHA: &str = "0000000000000000000000000000000000000000";

/// Keeps a push from hanging when the server is down.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Most commits in one request, and most bytes of commit text; the server takes
/// bodies of up to 2 MB, and JSON escaping makes the text longer.
const BATCH_COMMITS: usize = 500;
const BATCH_BYTES: usize = 500_000;

fn main() {
    let url = api_url(&server_url(), COMMITS_BATCH_ROUTE);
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

        let commits = match new_commits(old, new, &repo_path, ref_name) {
            Ok(commits) => commits,
            Err(err) => {
                eprintln!("rip hook: cannot list commits for {ref_name}: {err}");
                continue;
            }
        };
        let mut sent = 0;
        for batch in batches(&commits) {
            let result = agent
                .post(&url)
                .header("Authorization", &authorization)
                .send_json(batch);
            if let Err(err) = result {
                // The next batch would most likely fail the same way.
                eprintln!(
                    "rip hook: could not send {} of {} commits on {ref_name} to {url}: {err}",
                    commits.len() - sent,
                    commits.len()
                );
                break;
            }
            sent += batch.len();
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
/// its whole history; the server skips the ones it already has.
fn new_commits(old: &str, new: &str, repo_path: &str, ref_name: &str) -> Result<Vec<NewCommit>, String> {
    let range = if old == ZERO_SHA {
        new.to_string()
    } else {
        format!("{old}..{new}")
    };
    // NUL after every field, so a message with any characters in it still splits cleanly.
    let output = Command::new("git")
        .args(["rev-list", "--reverse", "--no-commit-header"])
        .args(["--format=%H%x00%an%x00%ae%x00%aI%x00%B%x00", &range])
        .output()
        .map_err(|err| format!("cannot run git: {err}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    parse_commits(&String::from_utf8_lossy(&output.stdout), repo_path, ref_name)
}

fn parse_commits(output: &str, repo_path: &str, ref_name: &str) -> Result<Vec<NewCommit>, String> {
    let fields: Vec<&str> = output.split('\0').collect();
    // The last piece is the newline after the last commit.
    fields
        .chunks_exact(5)
        .map(|commit| {
            let [hash, author_name, author_email, date, message] = commit else {
                unreachable!("chunks of five")
            };
            let hash = hash.trim_start();
            let timestamp = DateTime::parse_from_rfc3339(date)
                .map_err(|err| format!("bad author date {date:?} in {hash}: {err}"))?
                .to_utc();
            Ok(NewCommit {
                repo_path: repo_path.to_string(),
                hash_id: hash.to_string(),
                author_name: author_name.to_string(),
                author_email: author_email.to_string(),
                message: message.trim_end().to_string(),
                timestamp,
                ref_name: ref_name.to_string(),
            })
        })
        .collect()
}

/// `commits` in order, cut into pieces of at most [`BATCH_COMMITS`] and about
/// [`BATCH_BYTES`]. A single commit larger than that gets a piece of its own.
fn batches(mut commits: &[NewCommit]) -> Vec<&[NewCommit]> {
    let mut batches = Vec::new();
    while !commits.is_empty() {
        let mut bytes = 0;
        let fitting = commits
            .iter()
            .take(BATCH_COMMITS)
            .take_while(|commit| {
                bytes += size(commit);
                bytes <= BATCH_BYTES
            })
            .count();
        let (batch, rest) = commits.split_at(fitting.max(1));
        batches.push(batch);
        commits = rest;
    }
    batches
}

fn size(commit: &NewCommit) -> usize {
    // 250 for the hash, the date and the field names.
    250 + commit.repo_path.len()
        + commit.ref_name.len()
        + commit.author_name.len()
        + commit.author_email.len()
        + commit.message.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_git_output_and_batches_it() {
        let one = |hash: &str, message: &str| format!("{hash}\0Ada\0ada@example.com\02026-12-15T20:15:21+01:00\0{message}\0\n");
        let output = one("aa", "First\n\nBody\n") + &one("bb", "");
        let commits = parse_commits(&output, "/r/x.git", "refs/heads/main").unwrap();
        assert_eq!(commits.len(), 2);
        assert_eq!((commits[0].hash_id.as_str(), commits[0].message.as_str()), ("aa", "First\n\nBody"));
        assert_eq!((commits[1].hash_id.as_str(), commits[1].message.as_str()), ("bb", ""));
        assert!(parse_commits("", "", "").unwrap().is_empty());

        let mut many = vec![commits[0].clone(); BATCH_COMMITS + 1];
        let sizes = |commits: &[NewCommit]| batches(commits).iter().map(|b| b.len()).collect::<Vec<_>>();
        assert_eq!(sizes(&many), [BATCH_COMMITS, 1]);
        many.truncate(3);
        many[1].message = "x".repeat(BATCH_BYTES);
        assert_eq!(sizes(&many), [1, 1, 1]);
        assert!(sizes(&[]).is_empty());
    }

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

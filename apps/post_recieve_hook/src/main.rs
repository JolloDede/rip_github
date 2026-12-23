//! Git `post-receive` hook: sends every newly pushed commit to the server, many
//! per request.
//!
//! Git runs it inside the bare repository after the refs are updated and
//! writes one line per updated ref to stdin: `<old-sha> <new-sha> <ref-name>`.
//! The push has already succeeded at that point, so errors are printed (the
//! pusher sees them as `remote:` lines) and never fail the hook.

use std::{
    collections::HashMap,
    env,
    io::{self, Write},
    process::{Command, Stdio},
    time::Duration,
};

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

    let input = match io::read_to_string(io::stdin()) {
        Ok(input) => input,
        Err(err) => return eprintln!("rip hook: cannot read stdin: {err}"),
    };
    let mut updates = Vec::new();
    for line in input.lines() {
        match parse_ref_update(line) {
            // A deleted ref has nothing new to record.
            Some((_, new, _)) if new == ZERO_SHA => {}
            Some(update) => updates.push(update),
            None => eprintln!("rip hook: unexpected input line: {line}"),
        }
    }
    if updates.is_empty() {
        return;
    }

    // Branches first, so a commit pushed with its tag is recorded under the branch.
    let (branches, others): (Vec<_>, Vec<_>) = updates
        .into_iter()
        .partition(|(_, _, ref_name)| ref_name.starts_with("refs/heads/"));
    let commits = new_commits(&branches, &[], &repo_path).and_then(|mut commits| {
        commits.extend(new_commits(&others, &branches, &repo_path)?);
        Ok(commits)
    });
    let commits = match commits {
        Ok(commits) => commits,
        Err(err) => return eprintln!("rip hook: cannot list the pushed commits: {err}"),
    };
    let mut sent = 0;
    for batch in batches(&commits) {
        let result = agent
            .post(&url)
            .header("Authorization", &authorization)
            .send_json(batch);
        if let Err(err) = result {
            // The next batch would most likely fail the same way.
            return eprintln!(
                "rip hook: could not send {} of {} commits to {url}: {err}",
                commits.len() - sent,
                commits.len()
            );
        }
        sent += batch.len();
    }
}

/// Splits a stdin line into `(old, new, ref_name)`.
fn parse_ref_update(line: &str) -> Option<(&str, &str, &str)> {
    let mut parts = line.split_whitespace();
    let update = (parts.next()?, parts.next()?, parts.next()?);
    parts.next().is_none().then_some(update)
}

/// One updated ref: old sha, new sha, ref name.
type Update<'a> = (&'a str, &'a str, &'a str);

/// The commits the push added to the refs in `updates`, oldest first, each once
/// even when several refs have it, and without those also in the refs in `done`.
/// For a new ref that is its whole history; the server skips the ones it
/// already has.
fn new_commits(updates: &[Update], done: &[Update], repo_path: &str) -> Result<Vec<NewCommit>, String> {
    if updates.is_empty() {
        return Ok(Vec::new());
    }
    // One git for all refs: a push can bring thousands of tags.
    let mut revisions = String::new();
    let mut ref_names = HashMap::new();
    for (old, new, ref_name) in updates {
        revisions += &format!("{new}\n");
        if *old != ZERO_SHA {
            revisions += &format!("^{old}\n");
        }
        ref_names.entry(*new).or_insert(*ref_name);
    }
    for (_, new, _) in done {
        revisions += &format!("^{new}\n");
    }

    // NUL after every field, so a message with any characters in it still splits
    // cleanly. `%S` is the pushed sha that led to the commit.
    let mut git = Command::new("git")
        .args(["log", "--stdin", "--reverse", "--no-patch", "--no-show-signature"])
        .arg("--format=%H%x00%an%x00%ae%x00%aI%x00%S%x00%B%x00")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|err| format!("cannot run git: {err}"))?;
    // Git reads all of its input before it writes. Closed at the end of the line.
    let written = git.stdin.take().expect("stdin is piped").write_all(revisions.as_bytes());
    let output = git.wait_with_output().map_err(|err| format!("cannot run git: {err}"))?;
    if !output.status.success() {
        return Err(format!("git log failed with {}", output.status));
    }
    written.map_err(|err| format!("cannot write to git: {err}"))?;
    parse_commits(&String::from_utf8_lossy(&output.stdout), repo_path, &ref_names)
}

fn parse_commits(
    output: &str,
    repo_path: &str,
    ref_names: &HashMap<&str, &str>,
) -> Result<Vec<NewCommit>, String> {
    let fields: Vec<&str> = output.split('\0').collect();
    // The last piece is the newline after the last commit.
    fields
        .chunks_exact(6)
        .map(|commit| {
            let [hash, author_name, author_email, date, source, message] = commit else {
                unreachable!("chunks of six")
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
                ref_name: ref_names.get(source).unwrap_or(&"").to_string(),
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
        let one = |hash: &str, message: &str| format!("{hash}\0Ada\0ada@example.com\02026-12-15T20:15:21+01:00\0cc\0{message}\0\n");
        let output = one("aa", "First\n\nBody\n") + &one("bb", "");
        let commits = parse_commits(&output, "/r/x.git", &HashMap::from([("cc", "refs/heads/main")])).unwrap();
        assert_eq!(commits.len(), 2);
        assert_eq!((commits[0].hash_id.as_str(), commits[0].message.as_str()), ("aa", "First\n\nBody"));
        assert_eq!((commits[1].hash_id.as_str(), commits[1].message.as_str()), ("bb", ""));
        assert_eq!(commits[0].ref_name, "refs/heads/main");
        assert!(parse_commits("", "", &HashMap::new()).unwrap().is_empty());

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

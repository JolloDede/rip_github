//! Running `git http-backend` as a CGI program: the request body is streamed
//! to its stdin, its stdout is a CGI response (headers, a blank line, the
//! body) that is streamed back. git does the protocol work itself, including
//! protocol v2 (`GIT_PROTOCOL`) and gzip-compressed request bodies.

use std::{path::PathBuf, process::Stdio};

use axum::{
    body::{Body, Bytes},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout, Command},
};

/// A CGI response whose headers do not end within this many bytes is broken.
const HEADER_MAX: usize = 64 * 1024;
const CHUNK: usize = 64 * 1024;

/// Environment variables of the server that must not leak into git: they
/// would point it at another repository or change its configuration.
const REMOVED_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_CONFIG_PARAMETERS",
    "GIT_PROJECT_ROOT",
    "PATH_INFO",
];

/// One request for `git http-backend`. `repo_path` must come from the
/// repository row that `access::authorize` returned, never from the URL.
pub struct CgiRequest<'a> {
    /// The bare repository on disk.
    pub repo_path: &'a str,
    /// What follows the repository in the URL: `/info/refs`, `/git-upload-pack`
    /// or `/git-receive-pack`.
    pub path_suffix: &'static str,
    pub method: &'a str,
    pub query: &'a str,
    pub headers: &'a HeaderMap,
    /// The signed-in user, for `REMOTE_USER` (which hooks can read).
    pub remote_user: Option<&'a str>,
    /// Whether `git-receive-pack` (push) may run. Only for requests that
    /// `authorize` allowed to write.
    pub receive_pack: bool,
}

pub async fn run(request: CgiRequest<'_>, body: Body) -> Response {
    let mut command = Command::new("git");
    command
        .arg("http-backend")
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("PATH_TRANSLATED", format!("{}{}", request.repo_path, request.path_suffix))
        .env("REQUEST_METHOD", request.method)
        .env("QUERY_STRING", request.query)
        // http-backend enables receive-pack for any request with REMOTE_USER
        // unless told otherwise, so say it every time. GIT_CONFIG_COUNT also
        // replaces any GIT_CONFIG_KEY_* the server itself was started with.
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "http.receivepack")
        .env("GIT_CONFIG_VALUE_0", if request.receive_pack { "true" } else { "false" })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // A client that goes away mid-request takes git with it.
        .kill_on_drop(true);
    for name in REMOVED_ENV {
        command.env_remove(name);
    }
    let from_headers = [
        ("CONTENT_TYPE", header::CONTENT_TYPE),
        ("CONTENT_LENGTH", header::CONTENT_LENGTH),
        ("HTTP_CONTENT_ENCODING", header::CONTENT_ENCODING),
        ("GIT_PROTOCOL", HeaderName::from_static("git-protocol")),
    ];
    for (var, name) in from_headers {
        match request.headers.get(&name).and_then(|value| value.to_str().ok()) {
            Some(value) => command.env(var, value),
            None => command.env_remove(var),
        };
    }
    match request.remote_user {
        Some(user) => command.env("REMOTE_USER", user),
        None => command.env_remove("REMOTE_USER"),
    };

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => return internal_error(format!("starting git http-backend: {err}")),
    };

    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return internal_error("git http-backend has no pipes");
    };

    // The body goes in while the response comes out, so neither side waits
    // for the other to finish.
    tokio::spawn(async move {
        let mut chunks = body.into_data_stream();
        while let Some(chunk) = chunks.next().await {
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(err) => {
                    tracing::warn!("git http: reading the request body: {err}");
                    break;
                }
            };
            if stdin.write_all(&chunk).await.is_err() {
                // git stopped reading; its answer says why.
                break;
            }
        }
        // Dropping stdin closes it, which ends the body for git.
    });
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            tracing::warn!("git http-backend: {line}");
        }
    });

    let mut stdout = stdout;
    let (head, rest) = match read_head(&mut stdout).await {
        Ok(split) => split,
        Err(err) => {
            let _ = child.kill().await;
            return internal_error(format!("reading git http-backend's response: {err}"));
        }
    };
    let (status, headers) = match parse_head(&head) {
        Ok(parsed) => parsed,
        Err(err) => {
            let _ = child.kill().await;
            return internal_error(format!("git http-backend's response: {err}"));
        }
    };

    // Only the push itself, not the ref listing before it, can change branches.
    let pushed = (request.receive_pack && request.method == "POST")
        .then(|| PathBuf::from(request.repo_path));
    let mut response = Response::new(Body::from_stream(body_stream(rest, stdout, child, pushed)));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

/// Reads up to the blank line that ends the CGI headers. Returns the headers
/// and whatever body bytes came along with them.
async fn read_head(stdout: &mut (impl AsyncRead + Unpin)) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 8 * 1024];
    loop {
        if let Some((end, sep)) = find_blank_line(&buf) {
            let rest = buf.split_off(end + sep);
            buf.truncate(end);
            return Ok((buf, rest));
        }
        if buf.len() > HEADER_MAX {
            return Err(std::io::Error::other("headers too long"));
        }
        let n = stdout.read(&mut chunk).await?;
        if n == 0 {
            return Err(std::io::Error::other("ended before the headers did"));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

/// Where the headers end (`\r\n\r\n` or `\n\n`) and how long the separator is.
fn find_blank_line(buf: &[u8]) -> Option<(usize, usize)> {
    let crlf = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| (i, 4));
    let lf = buf.windows(2).position(|w| w == b"\n\n").map(|i| (i, 2));
    match (crlf, lf) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

/// The status (from `Status:`, 200 without one) and the other headers.
fn parse_head(head: &[u8]) -> Result<(StatusCode, HeaderMap), String> {
    let head = std::str::from_utf8(head).map_err(|_| "headers are not UTF-8".to_string())?;
    let mut status = StatusCode::OK;
    let mut headers = HeaderMap::new();
    for line in head.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| format!("bad header line {line:?}"))?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("status") {
            let code = value.split_whitespace().next().unwrap_or_default();
            status = code
                .parse::<u16>()
                .ok()
                .and_then(|code| StatusCode::from_u16(code).ok())
                .ok_or_else(|| format!("bad status {value:?}"))?;
            continue;
        }
        let name = HeaderName::from_bytes(name.trim().as_bytes())
            .map_err(|_| format!("bad header name {name:?}"))?;
        let value =
            HeaderValue::from_str(value).map_err(|_| format!("bad header value {value:?}"))?;
        headers.append(name, value);
    }
    Ok((status, headers))
}

/// The response body: `rest` first, then stdout until git closes it. The
/// child rides along so it is reaped at the end (or killed when the client
/// goes away and the stream is dropped). `pushed` is the repository a push went
/// to; its `HEAD` is checked before the response ends.
fn body_stream(
    rest: Vec<u8>,
    stdout: ChildStdout,
    child: Child,
    pushed: Option<PathBuf>,
) -> impl futures_util::Stream<Item = std::io::Result<Bytes>> {
    struct State {
        rest: Option<Vec<u8>>,
        stdout: ChildStdout,
        child: Child,
        pushed: Option<PathBuf>,
        buf: Vec<u8>,
    }
    let state = State { rest: Some(rest).filter(|rest| !rest.is_empty()), stdout, child, pushed, buf: vec![0u8; CHUNK] };
    stream::unfold(Some(state), |state| async move {
        let mut state = state?;
        if let Some(rest) = state.rest.take() {
            return Some((Ok(Bytes::from(rest)), Some(state)));
        }
        match state.stdout.read(&mut state.buf).await {
            Ok(0) => {
                match state.child.wait().await {
                    Ok(status) if !status.success() => {
                        tracing::warn!("git http-backend exited with {status}");
                    }
                    Ok(_) => {}
                    Err(err) => tracing::warn!("waiting for git http-backend: {err}"),
                }
                if let Some(repo) = &state.pushed {
                    crate::repos::ensure_head(repo).await;
                }
                None
            }
            Ok(n) => {
                let chunk = Bytes::copy_from_slice(&state.buf[..n]);
                Some((Ok(chunk), Some(state)))
            }
            Err(err) => Some((Err(err), None)),
        }
    })
}

fn internal_error(err: impl std::fmt::Display) -> Response {
    tracing::error!("git http: {err}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "Something went wrong\n",
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cgi_headers_give_the_status_and_the_rest() {
        let head = b"Status: 403 Forbidden\r\nContent-Type: text/plain\r\nExpires: Fri, 01 Jan 1980 00:00:00 GMT\r\n";
        let (status, headers) = parse_head(head).unwrap();
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(headers[header::CONTENT_TYPE], "text/plain");
        assert!(headers.contains_key(header::EXPIRES));
        assert!(!headers.contains_key("status"));

        let (status, _) = parse_head(b"Content-Type: x").unwrap();
        assert_eq!(status, StatusCode::OK);
        assert!(parse_head(b"no colon here").is_err());

        assert_eq!(find_blank_line(b"A: b\r\n\r\nbody"), Some((4, 4)));
        assert_eq!(find_blank_line(b"A: b\n\nbody"), Some((4, 2)));
        assert_eq!(find_blank_line(b"A: b\r\n"), None);
    }

    #[tokio::test]
    async fn head_and_body_split_at_the_blank_line() {
        let mut input: &[u8] = b"Content-Type: x\r\n\r\nPACK data";
        let (head, rest) = read_head(&mut input).await.unwrap();
        assert_eq!(head, b"Content-Type: x");
        assert_eq!(rest, b"PACK data");

        let mut short: &[u8] = b"Content-Type: x\r\n";
        assert!(read_head(&mut short).await.is_err());
    }
}

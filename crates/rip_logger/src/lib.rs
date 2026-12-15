//! Volleyball-style request logging for tower / axum.
//!
//! Every request gets a short colored id, and both of its lines carry it, so a
//! request and its response stay paired even when other requests interleave:
//!
//! ```text
//! 3fa1 ——> GET /login?next=%2F
//! 9c07 ——> GET /assets/index.css
//! 9c07 <—— 200 OK 23 B text/css (<—> 0.4 ms)
//! 3fa1 <—— 200 OK 1.21 KiB text/html; charset=utf-8 (<—> 2.1 ms)
//! ```
//!
//! The response line is printed once the body has been sent (or dropped), so the
//! size is what actually went out and the time includes streaming the body.
//!
//! ```ignore
//! let app = Router::new().route("/", get(handler)).layer(rip_logger::Volleyball::new());
//! ```

use std::{
    fmt,
    future::Future,
    io::{IsTerminal, Write},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll, ready},
    time::{Duration, Instant},
};

use bytes::Buf;
use http::{Method, Request, Response, StatusCode, Uri, header::CONTENT_TYPE};
use http_body::{Body, Frame, SizeHint};
use pin_project_lite::pin_project;
use tower_layer::Layer;
use tower_service::Service;

type Output = Arc<dyn Fn(&str) + Send + Sync>;

/// The layer. Add it with `Router::layer` (or any tower `ServiceBuilder`).
#[derive(Clone)]
pub struct Volleyball {
    color: bool,
    output: Output,
}

impl Volleyball {
    /// Prints to stdout, in color when stdout is a terminal and `NO_COLOR` is unset.
    pub fn new() -> Self {
        let color = std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
            && std::io::stdout().is_terminal();
        Self {
            color,
            output: Arc::new(|line: &str| {
                let _ = writeln!(std::io::stdout().lock(), "{line}");
            }),
        }
    }

    /// Force colors on or off.
    pub fn color(mut self, on: bool) -> Self {
        self.color = on;
        self
    }

    /// Send each finished line somewhere else than stdout, e.g. `tracing::info!`.
    pub fn output(mut self, f: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.output = Arc::new(f);
        self
    }
}

impl Default for Volleyball {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Volleyball {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Volleyball")
            .field("color", &self.color)
            .finish()
    }
}

impl<S> Layer<S> for Volleyball {
    type Service = VolleyballService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        VolleyballService {
            inner,
            config: self.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct VolleyballService<S> {
    inner: S,
    config: Volleyball,
}

impl<S, ReqBody, ResBody> Service<Request<ReqBody>> for VolleyballService<S>
where
    S: Service<Request<ReqBody>, Response = Response<ResBody>>,
    ResBody: Body,
{
    type Response = Response<LoggedBody<ResBody>>;
    type Error = S::Error;
    type Future = ResponseFuture<S::Future>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: Request<ReqBody>) -> Self::Future {
        let id = RequestId::next();
        let style = Style(self.config.color);
        (self.config.output)(&request_line(style, id, req.method(), req.uri()));

        ResponseFuture {
            inner: self.inner.call(req),
            pending: Some(Pending {
                id,
                start: Instant::now(),
                config: self.config.clone(),
                armed: true,
            }),
        }
    }
}

pin_project! {
    pub struct ResponseFuture<F> {
        #[pin]
        inner: F,
        pending: Option<Pending>,
    }
}

impl<F, B, E> Future for ResponseFuture<F>
where
    F: Future<Output = Result<Response<B>, E>>,
    B: Body,
{
    type Output = Result<Response<LoggedBody<B>>, E>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.project();
        let result = ready!(this.inner.poll(cx));
        let mut pending = this.pending.take().expect("polled after completion");
        pending.armed = false;

        Poll::Ready(result.map(|res| {
            let (parts, body) = res.into_parts();
            let log = Finish {
                id: pending.id,
                start: pending.start,
                config: pending.config.clone(),
                status: parts.status,
                content_type: parts
                    .headers
                    .get(CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned),
                size_hint: body.size_hint().exact(),
                bytes: 0,
                complete: false,
                failed: false,
            };
            Response::from_parts(parts, LoggedBody { inner: body, log })
        }))
    }
}

/// Lives in the future until the handler answers. Dropped while still armed
/// means the client went away (or a timeout fired) before there was a response.
struct Pending {
    id: RequestId,
    start: Instant,
    config: Volleyball,
    armed: bool,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.armed {
            let s = Style(self.config.color);
            (self.config.output)(&format!(
                "{} {} {} {}",
                s.id(self.id),
                s.dim("<——"),
                s.red("aborted before response"),
                s.gray(&format!("(<—> {})", Elapsed(self.start.elapsed()))),
            ));
        }
    }
}

pin_project! {
    /// The response body, counting the bytes that go out. The response line is
    /// printed when it is dropped, which hyper does once it has sent the body.
    pub struct LoggedBody<B> {
        #[pin]
        inner: B,
        log: Finish,
    }
}

impl<B: Body> Body for LoggedBody<B> {
    type Data = B::Data;
    type Error = B::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.project();
        let mut inner = this.inner;
        let frame = ready!(inner.as_mut().poll_frame(cx));
        match &frame {
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref() {
                    this.log.bytes += data.remaining() as u64;
                }
                // hyper stops polling once the body says it is done, so the
                // final `None` may never come.
                if inner.is_end_stream() || this.log.size_hint == Some(this.log.bytes) {
                    this.log.complete = true;
                }
            }
            Some(Err(_)) => this.log.failed = true,
            None => this.log.complete = true,
        }
        Poll::Ready(frame)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

struct Finish {
    id: RequestId,
    start: Instant,
    config: Volleyball,
    status: StatusCode,
    content_type: Option<String>,
    size_hint: Option<u64>,
    bytes: u64,
    complete: bool,
    failed: bool,
}

impl Drop for Finish {
    fn drop(&mut self) {
        let s = Style(self.config.color);
        // A body hyper never polled (HEAD, 304) still has a known size to show.
        let bytes = if self.bytes == 0 && !self.complete {
            self.size_hint.unwrap_or(0)
        } else {
            self.bytes
        };
        let mut line = format!(
            "{} {} {}",
            s.id(self.id),
            s.dim("<——"),
            s.status(self.status),
        );
        if let Some(reason) = self.status.canonical_reason() {
            line.push(' ');
            line.push_str(reason);
        }
        line.push(' ');
        line.push_str(&Size(bytes).to_string());
        if let Some(ct) = &self.content_type {
            line.push(' ');
            line.push_str(ct);
        }
        line.push(' ');
        line.push_str(&s.gray(&format!("(<—> {})", Elapsed(self.start.elapsed()))));
        if self.failed {
            line.push(' ');
            line.push_str(&s.red("body error"));
        } else if !self.complete && self.bytes > 0 {
            line.push(' ');
            line.push_str(&s.red("cut off"));
        }
        (self.config.output)(&line);
    }
}

fn request_line(s: Style, id: RequestId, method: &Method, uri: &Uri) -> String {
    let target = uri.path_and_query().map_or("/", |pq| pq.as_str());
    format!(
        "{} {} {} {}",
        s.id(id),
        s.dim("——>"),
        s.bold(method.as_str()),
        s.blue(target)
    )
}

/// Four hex digits plus a color. Consecutive requests always get different
/// colors, and the digits are scrambled so they don't look like a counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RequestId(u64);

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// Background colors for the id badge (ANSI 41..46: red, green, yellow, blue, magenta, cyan).
const ID_COLORS: [u8; 6] = [42, 43, 44, 45, 46, 41];

impl RequestId {
    fn next() -> Self {
        Self(NEXT_ID.fetch_add(1, Ordering::Relaxed))
    }

    fn hex(self) -> String {
        // splitmix64 finalizer
        let mut z = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        format!("{:04x}", z & 0xffff)
    }

    fn color(self) -> u8 {
        ID_COLORS[(self.0 % ID_COLORS.len() as u64) as usize]
    }
}

#[derive(Clone, Copy)]
struct Style(bool);

impl Style {
    fn paint(self, code: &str, text: &str) -> String {
        if self.0 {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }
    fn id(self, id: RequestId) -> String {
        if self.0 {
            // black text on a colored badge
            self.paint(&format!("30;{}", id.color()), &format!(" {} ", id.hex()))
        } else {
            id.hex()
        }
    }
    fn dim(self, t: &str) -> String {
        self.paint("2", t)
    }
    fn bold(self, t: &str) -> String {
        self.paint("1", t)
    }
    fn blue(self, t: &str) -> String {
        self.paint("34", t)
    }
    fn gray(self, t: &str) -> String {
        self.paint("90", t)
    }
    fn red(self, t: &str) -> String {
        self.paint("31", t)
    }
    fn status(self, status: StatusCode) -> String {
        let code = match status.as_u16() {
            500.. => "31",
            400..=499 => "33",
            300..=399 => "36",
            200..=299 => "32",
            _ => "37",
        };
        self.paint(code, status.as_str())
    }
}

struct Size(u64);

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = self.0 as f64;
        if b >= 1_048_576.0 {
            write!(f, "{:.2} MiB", b / 1_048_576.0)
        } else if b >= 1024.0 {
            write!(f, "{:.2} KiB", b / 1024.0)
        } else {
            write!(f, "{} B", self.0)
        }
    }
}

struct Elapsed(Duration);

impl fmt::Display for Elapsed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ms = self.0.as_secs_f64() * 1000.0;
        if ms >= 1000.0 {
            write!(f, "{:.2} s", ms / 1000.0)
        } else if ms < 1.0 {
            write!(f, "{} µs", self.0.as_micros())
        } else {
            write!(f, "{ms:.1} ms")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(Size(0).to_string(), "0 B");
        assert_eq!(Size(1023).to_string(), "1023 B");
        assert_eq!(Size(1536).to_string(), "1.50 KiB");
        assert_eq!(Size(3 * 1_048_576).to_string(), "3.00 MiB");
    }

    #[test]
    fn ids_are_four_hex_digits_and_neighbours_differ_in_color() {
        let a = RequestId(7);
        let b = RequestId(8);
        assert_eq!(a.hex().len(), 4);
        assert_ne!(a.hex(), b.hex());
        assert_ne!(a.color(), b.color());
    }

    #[test]
    fn plain_request_line() {
        let uri: Uri = "/repos?page=2".parse().unwrap();
        let id = RequestId(0);
        assert_eq!(
            request_line(Style(false), id, &Method::GET, &uri),
            format!("{} ——> GET /repos?page=2", id.hex())
        );
    }
}

use std::sync::{Arc, Mutex};

use axum::{Router, body::Body, http::Request, routing::get};
use rip_logger::Volleyball;
use tower::ServiceExt;

fn app(lines: Arc<Mutex<Vec<String>>>) -> Router {
    Router::new()
        .route("/hello", get(|| async { "hello world" }))
        .layer(
            Volleyball::new()
                .color(false)
                .output(move |line| lines.lock().unwrap().push(line.to_owned())),
        )
}

#[tokio::test]
async fn logs_paired_request_and_response() {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let res = app(lines.clone())
        .oneshot(Request::get("/hello?x=1").body(Body::empty()).unwrap())
        .await
        .unwrap();
    // Reading the body to the end and dropping it is what prints the response line.
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(&body[..], b"hello world");

    let lines = lines.lock().unwrap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    let (id, req) = lines[0].split_once(' ').unwrap();
    assert_eq!(req, "——> GET /hello?x=1");
    assert!(!lines[1].contains("cut off"), "{}", lines[1]);
    assert!(
        lines[1].starts_with(&format!(
            "{id} <—— 200 OK 11 B text/plain; charset=utf-8 (<—> "
        )),
        "{}",
        lines[1]
    );
}

#[tokio::test]
async fn unknown_route_is_404() {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let res = app(lines.clone())
        .oneshot(Request::get("/nope").body(Body::empty()).unwrap())
        .await
        .unwrap();
    drop(res);
    let lines = lines.lock().unwrap();
    assert!(lines[1].contains("<—— 404 Not Found 0 B"), "{}", lines[1]);
}

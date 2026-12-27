//! Take a small request in whole before anything answers it.
//!
//! Many steps need nothing from the body, so their answer can be on its way while the body still
//! arrives. The connection then ends at once, and in place of the answer the other side reads
//! "connection reset", or "invalid argument" on a Mac.
use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::extract::Request;
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// Files and other long bodies stay with the routes that read them.
const SMALL: usize = 64 * 1024;
const PATIENCE: Duration = Duration::from_secs(10);

pub(crate) async fn take(request: Request, next: Next) -> Response {
    let length = request.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<usize>().ok());
    if !length.is_some_and(|length| (1..=SMALL).contains(&length)) {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    match tokio::time::timeout(PATIENCE, to_bytes(body, SMALL)).await {
        Ok(Ok(body)) => next.run(Request::from_parts(parts, Body::from(body))).await,
        _ => StatusCode::REQUEST_TIMEOUT.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use axum::{middleware, routing::post, Router};

    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_answer_comes_after_a_slow_body_and_the_connection_lives_on() {
        let app = Router::new().route("/", post(|| async { "done" })).layer(middleware::from_fn(take));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        tokio::task::spawn_blocking(move || {
            let mut socket = std::net::TcpStream::connect(address).unwrap();
            for _ in 0..2 {
                socket.write_all(b"POST / HTTP/1.1\r\nHost: eva\r\nContent-Length: 2\r\n\r\n").unwrap();
                socket.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
                assert!(socket.read(&mut [0; 1]).is_err(), "answered before the body was there");
                socket.write_all(b"{}").unwrap();
                socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                let mut answer = String::new();
                while !answer.ends_with("done") {
                    let mut part = [0; 512];
                    let read = socket.read(&mut part).unwrap();
                    assert!(read > 0, "the connection ended: {answer}");
                    answer.push_str(std::str::from_utf8(&part[..read]).unwrap());
                }
            }
        })
        .await
        .unwrap();
    }
}

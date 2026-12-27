//! Streamable HTTP MCP transport (POST JSON/SSE, Mcp-Session-Id, DELETE shutdown).

use std::collections::BTreeMap;
use std::error::Error as _;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use crate::config::SecretValue;
use crate::error::{scrub_secrets, McpError};
use crate::protocol::{
    extract_rpc_response_from_sse, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse,
    HEADER_PROTOCOL_VERSION, HEADER_SESSION_ID,
};
use crate::transport::Transport;

/// Streamable HTTP transport per MCP specification 2025-11-25.
pub(crate) struct HttpTransport {
    agent: ureq::Agent,
    url: String,
    headers: BTreeMap<String, String>,
    secret_headers: BTreeMap<String, SecretValue>,
    secrets: Vec<String>,
    session_id: Mutex<Option<String>>,
    protocol_version: Mutex<Option<String>>,
    closed: AtomicBool,
    max_response_bytes: usize,
    shutdown_timeout: Duration,
}

impl HttpTransport {
    pub fn new(
        url: String,
        headers: BTreeMap<String, String>,
        secret_headers: BTreeMap<String, SecretValue>,
        secrets: Vec<String>,
        max_response_bytes: usize,
        shutdown_timeout: Duration,
    ) -> Self {
        // Never follow HTTP redirects so secret headers cannot be forwarded to another host.
        let agent = ureq::AgentBuilder::new().redirects(0).build();
        Self {
            agent,
            url,
            headers,
            secret_headers,
            secrets,
            session_id: Mutex::new(None),
            protocol_version: Mutex::new(None),
            closed: AtomicBool::new(false),
            max_response_bytes,
            shutdown_timeout,
        }
    }

    fn apply_headers(
        &self,
        mut req: ureq::Request,
        session_id: Option<&str>,
        protocol_version: Option<&str>,
    ) -> ureq::Request {
        req = req.set("Accept", "application/json, text/event-stream");
        if let Some(sid) = session_id {
            req = req.set(HEADER_SESSION_ID, sid);
        }
        if let Some(ver) = protocol_version {
            req = req.set(HEADER_PROTOCOL_VERSION, ver);
        }
        for (k, v) in &self.headers {
            req = req.set(k, v);
        }
        for (k, v) in &self.secret_headers {
            req = req.set(k, v.expose());
        }
        req
    }

    fn current_session_and_version(&self) -> (Option<String>, Option<String>) {
        let sid = self.session_id.lock().ok().and_then(|g| g.clone());
        let ver = self.protocol_version.lock().ok().and_then(|g| g.clone());
        (sid, ver)
    }

    fn post_once(
        agent: ureq::Agent,
        url: String,
        headers: BTreeMap<String, String>,
        secret_headers: BTreeMap<String, SecretValue>,
        secrets: Vec<String>,
        session_id: Option<String>,
        protocol_version: Option<String>,
        body_json: String,
        timeout: Duration,
        max_response_bytes: usize,
        operation: String,
        expected_id: u64,
    ) -> Result<(JsonRpcResponse, Option<String>), McpError> {
        let mut req = agent
            .post(&url)
            .timeout(timeout)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json, text/event-stream");
        if let Some(sid) = session_id.as_deref() {
            req = req.set(HEADER_SESSION_ID, sid);
        }
        if let Some(ver) = protocol_version.as_deref() {
            req = req.set(HEADER_PROTOCOL_VERSION, ver);
        }
        for (k, v) in &headers {
            req = req.set(k, v);
        }
        for (k, v) in &secret_headers {
            req = req.set(k, v.expose());
        }

        let mut sent = eva_harness::sent(|| req.clone().send_string(&body_json));
        // A server may refuse and hang up before its answer was read. Asking again is safe only for
        // what changes nothing.
        for _ in 0..4 {
            let again = matches!(operation.as_str(), "initialize" | "tools/list")
                && matches!(&sent, Err(ureq::Error::Transport(t)) if hung_up(t));
            if !again {
                break;
            }
            sent = eva_harness::sent(|| req.clone().send_string(&body_json));
        }
        let resp = match sent {
            Ok(r) => r,
            Err(ureq::Error::Status(401, r)) => {
                let challenge = r.header("WWW-Authenticate").unwrap_or_default();
                let challenge = scrub_secrets(challenge, &secrets).chars().take(2000).collect();
                return Err(McpError::SignInNeeded { operation, challenge });
            }
            Err(ureq::Error::Status(code, r)) => {
                let text = read_bounded_body(r, max_response_bytes).unwrap_or_default();
                let cleaned = scrub_secrets(&text, &secrets);
                return Err(McpError::Transport(format!(
                    "HTTP {code} during {operation}: {}",
                    cleaned.trim()
                )));
            }
            Err(ureq::Error::Transport(t)) => {
                if is_timeout_error(&t) {
                    return Err(McpError::Timeout { operation, timeout });
                }
                let msg = scrub_secrets(&t.to_string(), &secrets);
                return Err(McpError::Transport(format!(
                    "HTTP request failed during {operation}: {msg}"
                )));
            }
        };

        let new_session = resp
            .header(HEADER_SESSION_ID)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let content_type = resp
            .header("Content-Type")
            .unwrap_or("application/json")
            .to_ascii_lowercase();

        let body = read_bounded_body(resp, max_response_bytes).map_err(|e| match e {
            BodyReadError::Timeout => McpError::Timeout {
                operation: operation.clone(),
                timeout,
            },
            BodyReadError::Other(msg) => McpError::Transport(scrub_secrets(
                &format!("failed to read HTTP response during {operation}: {msg}"),
                &secrets,
            )),
        })?;

        let mut parsed = if content_type.starts_with("text/event-stream") {
            extract_rpc_response_from_sse(&body, expected_id)?
        } else {
            serde_json::from_str::<JsonRpcResponse>(&body).map_err(|e| {
                McpError::Protocol(scrub_secrets(
                    &format!("invalid JSON-RPC response during {operation}: {e}"),
                    &secrets,
                ))
            })?
        };

        if let Some(err) = parsed.error.as_mut() {
            err.message = scrub_secrets(&err.message, &secrets);
        }

        Ok((parsed, new_session))
    }
}

impl Transport for HttpTransport {
    fn send_request(
        &self,
        request: &JsonRpcRequest,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<JsonRpcResponse, McpError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(McpError::Closed);
        }
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(McpError::Cancelled {
                operation: request.method.clone(),
            });
        }

        let body_json = serde_json::to_string(request)
            .map_err(|e| McpError::Protocol(format!("failed to encode request: {e}")))?;
        let (sid, ver) = self.current_session_and_version();

        let outcome = if let Some(cancel_flag) = cancel {
            let agent = self.agent.clone();
            let url = self.url.clone();
            let headers = self.headers.clone();
            let secret_headers = self.secret_headers.clone();
            let secrets = self.secrets.clone();
            let max_bytes = self.max_response_bytes;
            let op = request.method.clone();
            let req_id = request.id;

            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let res = Self::post_once(
                    agent,
                    url,
                    headers,
                    secret_headers,
                    secrets,
                    sid,
                    ver,
                    body_json,
                    timeout,
                    max_bytes,
                    op,
                    req_id,
                );
                let _ = tx.send(res);
            });

            let deadline = Instant::now() + timeout;
            loop {
                if cancel_flag.load(Ordering::Relaxed) {
                    return Err(McpError::Cancelled {
                        operation: request.method.clone(),
                    });
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(McpError::Timeout {
                        operation: request.method.clone(),
                        timeout,
                    });
                }
                let slice = remaining.min(Duration::from_millis(25));
                match rx.recv_timeout(slice) {
                    Ok(res) => break res,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(McpError::Transport(
                            "HTTP worker thread exited unexpectedly".to_string(),
                        ));
                    }
                }
            }
        } else {
            Self::post_once(
                self.agent.clone(),
                self.url.clone(),
                self.headers.clone(),
                self.secret_headers.clone(),
                self.secrets.clone(),
                sid,
                ver,
                body_json,
                timeout,
                self.max_response_bytes,
                request.method.clone(),
                request.id,
            )
        };

        let (resp, new_session) = outcome?;
        if let Some(new_sid) = new_session {
            if let Ok(mut guard) = self.session_id.lock() {
                *guard = Some(new_sid);
            }
        }
        Ok(resp)
    }

    fn send_notification(
        &self,
        notification: &JsonRpcNotification,
        timeout: Duration,
    ) -> Result<(), McpError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(McpError::Closed);
        }
        let body_json = serde_json::to_string(notification)
            .map_err(|e| McpError::Protocol(format!("failed to encode notification: {e}")))?;
        let (sid, ver) = self.current_session_and_version();

        let req = self
            .apply_headers(self.agent.post(&self.url), sid.as_deref(), ver.as_deref())
            .timeout(timeout)
            .set("Content-Type", "application/json");

        match eva_harness::sent(|| req.send_string(&body_json)) {
            Ok(resp) => {
                if let Some(new_sid) = resp
                    .header(HEADER_SESSION_ID)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Ok(mut guard) = self.session_id.lock() {
                        *guard = Some(new_sid.to_string());
                    }
                }
                Ok(())
            }
            Err(ureq::Error::Status(code, r)) => {
                let text = read_bounded_body(r, self.max_response_bytes).unwrap_or_default();
                let cleaned = scrub_secrets(&text, &self.secrets);
                Err(McpError::Transport(format!(
                    "HTTP {code} sending notification '{}': {}",
                    notification.method,
                    cleaned.trim()
                )))
            }
            Err(ureq::Error::Transport(t)) => {
                if is_timeout_error(&t) {
                    return Err(McpError::Timeout {
                        operation: notification.method.clone(),
                        timeout,
                    });
                }
                let msg = scrub_secrets(&t.to_string(), &self.secrets);
                Err(McpError::Transport(format!(
                    "HTTP notification '{}' failed: {msg}",
                    notification.method
                )))
            }
        }
    }

    fn set_protocol_version(&self, version: &str) {
        if let Ok(mut guard) = self.protocol_version.lock() {
            *guard = Some(version.to_string());
        }
    }

    fn close(&self, timeout: Duration) -> Result<(), McpError> {
        if self.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let (sid, ver) = self.current_session_and_version();
        let Some(sid) = sid else {
            return Ok(());
        };
        let req = self
            .apply_headers(self.agent.delete(&self.url), Some(&sid), ver.as_deref())
            .timeout(timeout);
        match eva_harness::sent(|| req.call()) {
            Ok(_) => Ok(()),
            Err(ureq::Error::Status(404 | 405, _)) => Ok(()),
            Err(_) => Ok(()),
        }
    }
}

impl Drop for HttpTransport {
    fn drop(&mut self) {
        let _ = self.close(self.shutdown_timeout);
    }
}

enum BodyReadError {
    Timeout,
    Other(String),
}

fn read_bounded_body(resp: ureq::Response, max_bytes: usize) -> Result<String, BodyReadError> {
    let mut reader = resp.into_reader().take((max_bytes as u64).saturating_add(1));
    let mut buf = Vec::new();
    reader.read_to_end(&mut buf).map_err(|e| {
        if is_timeout_io_error(&e) {
            BodyReadError::Timeout
        } else {
            BodyReadError::Other(e.to_string())
        }
    })?;
    if buf.len() > max_bytes {
        return Err(BodyReadError::Other(format!(
            "response exceeded {max_bytes} byte limit"
        )));
    }
    String::from_utf8(buf)
        .map_err(|e| BodyReadError::Other(format!("response is not valid UTF-8: {e}")))
}

fn is_timeout_io_error(err: &std::io::Error) -> bool {
    if matches!(
        err.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ) {
        return true;
    }
    if matches!(err.raw_os_error(), Some(10060 | 10035)) {
        return true;
    }
    let msg = err.to_string().to_ascii_lowercase();
    msg.contains("timed out") || msg.contains("timeout")
}

fn is_timeout_error(err: &ureq::Transport) -> bool {
    let mut source = err.source();
    while let Some(s) = source {
        if let Some(io_err) = s.downcast_ref::<std::io::Error>() {
            if is_timeout_io_error(io_err) {
                return true;
            }
        }
        source = s.source();
    }
    let msg = err.to_string().to_ascii_lowercase();
    msg.contains("timed out") || msg.contains("timeout")
}

/// The other side closed the connection before its answer was read.
fn hung_up(err: &ureq::Transport) -> bool {
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
    let mut source = err.source();
    while let Some(s) = source {
        if let Some(io_err) = s.downcast_ref::<std::io::Error>() {
            // A Mac answers "Invalid argument" when a time limit is set on such a connection.
            let mac = cfg!(target_os = "macos") && io_err.to_string().contains("(os error 22)");
            if mac || matches!(io_err.kind(), BrokenPipe | ConnectionAborted | ConnectionReset | UnexpectedEof) {
                return true;
            }
        }
        source = s.source();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that hangs up on the first two calls and then refuses the key.
    fn hangs_up_twice(method: &str) -> (Result<JsonRpcResponse, McpError>, usize) {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = calls.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let call = seen.fetch_add(1, Ordering::SeqCst);
                let _ = stream.read(&mut [0; 1]);
                if call < 2 {
                    continue;
                }
                let _ = stream.read(&mut [0; 4096]);
                let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
                let _ = stream.read(&mut [0; 4096]);
            }
        });
        let transport = HttpTransport::new(url, BTreeMap::new(), BTreeMap::new(), Vec::new(), 1000, Duration::from_secs(1));
        let answer = transport.send_request(&JsonRpcRequest::new(1, method, None), Duration::from_secs(20), None);
        (answer, calls.load(Ordering::SeqCst))
    }

    #[test]
    fn a_server_that_hangs_up_is_asked_again_only_for_what_changes_nothing() {
        for method in ["initialize", "tools/list"] {
            let (answer, calls) = hangs_up_twice(method);
            assert!(matches!(answer, Err(McpError::SignInNeeded { .. })), "{method}: {answer:?}");
            assert_eq!(calls, 3, "{method}");
        }
        let (answer, calls) = hangs_up_twice("tools/call");
        assert!(matches!(answer, Err(McpError::Transport(_))), "{answer:?}");
        assert_eq!(calls, 1, "a call that may change something went out twice");
    }

    /// It answers before it has read the request, and hangs up. On a Mac this made `ureq` stop the thread.
    #[test]
    fn a_refusal_before_the_request_was_read_never_stops_the_thread() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let mut stream = stream.unwrap();
                let _ = stream.read(&mut [0; 1]);
                let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
                // It hangs up a little later each time, so that some calls meet the bad moment.
                let answered = Instant::now();
                while answered.elapsed() < Duration::from_micros(n as u64 % 100) {}
            }
        });
        let transport = HttpTransport::new(url, BTreeMap::new(), BTreeMap::new(), Vec::new(), 1000, Duration::from_secs(1));
        for _ in 0..1000 {
            let answer = transport.send_request(&JsonRpcRequest::new(1, "initialize", None), Duration::from_secs(20), None);
            assert!(matches!(answer, Err(McpError::SignInNeeded { .. } | McpError::Transport(_))), "{answer:?}");
        }
    }

    #[test]
    fn windows_style_timeout_io_error_is_detected() {
        let win_err = std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "A connection attempt failed because the connected party did not properly respond after a period of time",
        );
        assert!(is_timeout_io_error(&win_err));

        let would_block = std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            "A non-blocking socket operation could not be completed immediately",
        );
        assert!(is_timeout_io_error(&would_block));

        let other = std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset");
        assert!(!is_timeout_io_error(&other));
    }
}

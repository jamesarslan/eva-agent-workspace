//! Small authenticated HTTP client for talking to this install's own `eva-d` daemon.

use std::fmt;
use std::path::Path;
use std::time::Duration;

use eva_setup::{RealHost, SetupHost, TOKEN_FILE_NAME};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use crate::service_cmd::{
    daemon_not_answering_message, daemon_on_path, probe_daemon_identity, DaemonIdentity,
    RealServiceRuntime, ServiceRuntime, OTHER_COPY_MESSAGE,
};
use crate::setup_cmd::{daemon_data_dir, read_token_from_file, resolve_daemon_bin};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Bearer token read from `secrets.env`. Redacted in `Debug` and never implements `Display`
/// so it cannot accidentally leak into stdout, stderr, logs, or error messages.
#[derive(Clone)]
pub(crate) struct SecretToken(String);

impl SecretToken {
    pub(crate) fn new(value: String) -> Self {
        Self(value)
    }

    fn as_bearer_header(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

impl fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretToken([redacted])")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DaemonError {
    NotRunning(String),
    OtherCopy(String),
    Config(String),
    Unauthorized,
    NotFound { message: Option<String> },
    BadRequest { message: String, field: Option<String> },
    Conflict(String),
    HttpStatus { status: u16, message: String },
    Transport(String),
    InvalidJson(String),
}

impl DaemonError {
    /// Plain-language message suitable for showing directly to a user.
    /// Never contains the bearer token.
    pub(crate) fn user_message(&self) -> String {
        match self {
            DaemonError::NotRunning(msg)
            | DaemonError::OtherCopy(msg)
            | DaemonError::Config(msg)
            | DaemonError::Conflict(msg)
            | DaemonError::Transport(msg)
            | DaemonError::InvalidJson(msg) => msg.clone(),
            DaemonError::Unauthorized => {
                "Eva's daemon rejected this install's sign-in token; check secrets.env or run `eva setup`."
                    .to_string()
            }
            DaemonError::NotFound { message: Some(msg) } => msg.clone(),
            DaemonError::NotFound { message: None } => {
                "The requested resource was not found on Eva's daemon.".to_string()
            }
            DaemonError::BadRequest {
                message,
                field: Some(field),
            } => format!("{message} (field: {field})"),
            DaemonError::BadRequest {
                message,
                field: None,
            } => message.clone(),
            DaemonError::HttpStatus { status, message } => {
                if message.is_empty() {
                    format!("Eva's daemon returned HTTP {status}.")
                } else {
                    message.clone()
                }
            }
        }
    }
}

impl fmt::Display for DaemonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.user_message())
    }
}

pub(crate) struct DaemonClient {
    base_url: String,
    not_answering_message: String,
    token: SecretToken,
    agent: ureq::Agent,
}

impl DaemonClient {
    /// Connect to this install's daemon using the active home/EVA_HOME directory.
    pub(crate) fn connect_local() -> Result<Self, DaemonError> {
        Self::connect_to(&daemon_data_dir(&RealHost::new().home_dir()))
    }

    /// Connect to the Eva with this data folder.
    pub(crate) fn connect_to(data_dir: &Path) -> Result<Self, DaemonError> {
        let host = RealHost::new();
        let daemon_bin = resolve_daemon_bin(host.platform());
        let on_path = daemon_on_path(host.platform());
        Self::connect_for_with(&host, &RealServiceRuntime, data_dir, &daemon_bin, on_path)
    }

    /// Resolve address, verify daemon identity (refusing any foreign copy before reading or
    /// sending the token), and load this install's bearer token from `secrets.env`.
    #[cfg(test)]
    pub(crate) fn connect_for(
        runtime: &dyn ServiceRuntime,
        data_dir: &Path,
    ) -> Result<Self, DaemonError> {
        let host = RealHost::new();
        let daemon_bin = resolve_daemon_bin(host.platform());
        let on_path = daemon_on_path(host.platform());
        Self::connect_for_with(&host, runtime, data_dir, &daemon_bin, on_path)
    }

    pub(crate) fn connect_for_with(
        host: &dyn SetupHost,
        runtime: &dyn ServiceRuntime,
        data_dir: &Path,
        daemon_bin: &Path,
        on_path: bool,
    ) -> Result<Self, DaemonError> {
        let probe = probe_daemon_identity(runtime, data_dir).map_err(DaemonError::Config)?;
        let base_url = format_base_url(&probe.connect_host, probe.port);
        let not_answering_message =
            daemon_not_answering_message(&base_url, host, data_dir, daemon_bin, on_path);

        match probe.identity {
            DaemonIdentity::ThisCopy(_) => {}
            DaemonIdentity::OtherCopy { .. } => {
                return Err(DaemonError::OtherCopy(format!(
                    "{OTHER_COPY_MESSAGE} (answering at {}).",
                    probe.url
                )));
            }
            DaemonIdentity::NotRunning(_) => {
                return Err(DaemonError::NotRunning(not_answering_message));
            }
        }

        let token_path = data_dir.join(TOKEN_FILE_NAME);
        let raw_token = read_token_from_file(&token_path).map_err(DaemonError::Config)?;

        let agent = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_read(READ_TIMEOUT)
            .timeout_write(WRITE_TIMEOUT)
            .build();

        Ok(Self {
            base_url,
            not_answering_message,
            token: SecretToken::new(raw_token),
            agent,
        })
    }

    /// Never follow a redirect or hand provider credentials to a proxy. The
    /// configured service must also be this install and use a loopback IP.
    pub(crate) fn for_messaging(data_dir: &Path) -> Result<Self, DaemonError> {
        let mut client = Self::connect_to(data_dir)?;
        if !loopback_origin(&client.base_url) {
            return Err(DaemonError::Config("Set up messaging on the computer running Eva.".into()));
        }
        client.agent = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .redirects(0)
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_read(READ_TIMEOUT)
            .timeout_write(WRITE_TIMEOUT)
            .build();
        Ok(client)
    }

    pub(crate) fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Open a streaming Server-Sent Events connection to `path` with no read timeout so
    /// long-running turns and idle waits stay connected until the server closes or the caller drops
    /// the reader.
    pub(crate) fn open_sse(&self, path: &str) -> Result<Box<dyn std::io::Read + Send>, DaemonError> {
        let url = self.url_for(path);
        let sse_agent = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_write(WRITE_TIMEOUT)
            .build();
        let req = sse_agent
            .get(&url)
            .set("Authorization", &self.token.as_bearer_header())
            .set("Accept", "text/event-stream")
            .set("Cache-Control", "no-cache");
        match req.call() {
            Ok(resp) => Ok(resp.into_reader()),
            Err(err) => Err(map_ureq_error(
                err,
                &self.base_url,
                &self.not_answering_message,
            )),
        }
    }

    pub(crate) fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, DaemonError> {
        let url = self.url_for(path);
        let req = self
            .agent
            .get(&url)
            .set("Authorization", &self.token.as_bearer_header())
            .set("Accept", "application/json");
        self.send_and_decode(req)
    }

    pub(crate) fn post_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, DaemonError> {
        let url = self.url_for(path);
        let req = self
            .agent
            .post(&url)
            .set("Authorization", &self.token.as_bearer_header())
            .set("Accept", "application/json")
            .set("Content-Type", "application/json");
        let payload = serde_json::to_string(body)
            .map_err(|e| DaemonError::InvalidJson(format!("Could not encode request: {e}")))?;
        self.send_string_and_decode(req, &payload)
    }

    pub(crate) fn post_empty<T: DeserializeOwned>(&self, path: &str) -> Result<T, DaemonError> {
        let url = self.url_for(path);
        let req = self
            .agent
            .post(&url)
            .set("Authorization", &self.token.as_bearer_header())
            .set("Accept", "application/json");
        self.send_and_decode(req)
    }

    pub(crate) fn put_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, DaemonError> {
        let url = self.url_for(path);
        let req = self
            .agent
            .put(&url)
            .set("Authorization", &self.token.as_bearer_header())
            .set("Accept", "application/json")
            .set("Content-Type", "application/json");
        let payload = serde_json::to_string(body)
            .map_err(|e| DaemonError::InvalidJson(format!("Could not encode request: {e}")))?;
        self.send_string_and_decode(req, &payload)
    }

    pub(crate) fn patch_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, DaemonError> {
        let url = self.url_for(path);
        let req = self
            .agent
            .request("PATCH", &url)
            .set("Authorization", &self.token.as_bearer_header())
            .set("Accept", "application/json")
            .set("Content-Type", "application/json");
        let payload = serde_json::to_string(body)
            .map_err(|e| DaemonError::InvalidJson(format!("Could not encode request: {e}")))?;
        self.send_string_and_decode(req, &payload)
    }

    pub(crate) fn delete_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, DaemonError> {
        let url = self.url_for(path);
        let req = self
            .agent
            .delete(&url)
            .set("Authorization", &self.token.as_bearer_header())
            .set("Accept", "application/json");
        self.send_and_decode(req)
    }

    pub(crate) fn delete_json_body<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, DaemonError> {
        let url = self.url_for(path);
        let req = self
            .agent
            .delete(&url)
            .set("Authorization", &self.token.as_bearer_header())
            .set("Accept", "application/json")
            .set("Content-Type", "application/json");
        let payload = serde_json::to_string(body)
            .map_err(|e| DaemonError::InvalidJson(format!("Could not encode request: {e}")))?;
        self.send_string_and_decode(req, &payload)
    }

    /// One request whose answer is returned whatever its status: `(status, JSON body)` (`null` when
    /// the body is not JSON). Only a daemon that does not answer is an error.
    pub(crate) fn request_value(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), DaemonError> {
        let url = self.url_for(path);
        let req = self
            .agent
            .request(method, &url)
            .set("Authorization", &self.token.as_bearer_header())
            .set("Accept", "application/json");
        let res = match body {
            Some(b) => req
                .set("Content-Type", "application/json")
                .send_string(&b.to_string()),
            None => req.call(),
        };
        self.answer_of(res)
    }

    /// A request with the headers Eva asks of a person's own computer: the same local origin a
    /// browser window on this computer would name. Eva checks them on top of the sign-in token.
    fn from_this_computer(&self, method: &str, path: &str, headers: &[(&str, &str)], agent: &ureq::Agent) -> ureq::Request {
        let mut req = agent
            .request(method, &self.url_for(path))
            .set("Authorization", &self.token.as_bearer_header())
            .set("Origin", &self.base_url)
            .set("Sec-Fetch-Site", "same-origin");
        for (name, value) in headers {
            req = req.set(name, value);
        }
        req
    }

    /// [`Self::request_value`] for things only a person at this computer may do.
    pub(crate) fn request_here(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<(u16, Value), DaemonError> {
        let mut req = self.from_this_computer(method, path, headers, &self.agent).set("Accept", "application/json");
        if path.ends_with("/shorten") || path.ends_with("/aside") {
            // A model writes before Eva answers these.
            req = req.timeout(Duration::from_secs(600));
        }
        self.answer_of(match body {
            Some(b) => req.set("Content-Type", "application/json").send_string(&b.to_string()),
            None => req.call(),
        })
    }

    /// Read something and wait at most so long for the answer, whatever its status.
    #[cfg(windows)]
    pub(crate) fn get_within(&self, path: &str, limit: Duration) -> Result<(u16, Value), DaemonError> {
        let req = self.agent.get(&self.url_for(path)).timeout(limit).set("Authorization", &self.token.as_bearer_header());
        self.answer_of(req.set("Accept", "application/json").call())
    }

    /// Post bytes as they are and wait so long for the answer, whatever its status.
    pub(crate) fn post_bytes(&self, path: &str, body: &[u8], limit: Duration) -> Result<(u16, Value), DaemonError> {
        let req = self
            .agent
            .post(&self.url_for(path))
            .timeout(limit)
            .set("Authorization", &self.token.as_bearer_header())
            .set("Accept", "application/json")
            .set("Content-Type", "application/octet-stream");
        self.answer_of(req.send_bytes(body))
    }

    /// Post a file as it is, piece by piece. Reading a large one takes Eva a while.
    pub(crate) fn upload_here(&self, path: &str, file: &Path) -> Result<(u16, Value), DaemonError> {
        const READING: Duration = Duration::from_secs(120);
        let unreadable = |e: std::io::Error| DaemonError::Config(format!("Could not read {}: {e}", file.display()));
        let bytes = std::fs::File::open(file).map_err(unreadable)?;
        let size = bytes.metadata().map_err(unreadable)?.len();
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_write(WRITE_TIMEOUT)
            .timeout_read(READING)
            .build();
        self.answer_of(
            self.from_this_computer("POST", path, &[], &agent)
                .set("Accept", "application/json")
                .set("Content-Type", "application/octet-stream")
                .set("Content-Length", &size.to_string())
                .send(std::io::Read::take(bytes, size)),
        )
    }

    /// Post `body` and read the answer as it is written. A refusal comes back as its status and
    /// JSON body.
    pub(crate) fn stream_here(
        &self,
        path: &str,
        headers: &[(&str, &str)],
        body: &Value,
    ) -> Result<Result<Box<dyn std::io::Read + Send>, (u16, Value)>, DaemonError> {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_write(WRITE_TIMEOUT)
            .build();
        let sent = self
            .from_this_computer("POST", path, headers, &agent)
            .set("Accept", "text/event-stream")
            .set("Content-Type", "application/json")
            .send_string(&body.to_string());
        match sent {
            Ok(resp) => Ok(Ok(resp.into_reader())),
            Err(err) => self.answer_of(Err(err)).map(Err),
        }
    }

    fn answer_of(&self, res: Result<ureq::Response, ureq::Error>) -> Result<(u16, Value), DaemonError> {
        let read = |resp: ureq::Response| -> Value {
            resp.into_string()
                .ok()
                .and_then(|t| serde_json::from_str(t.trim()).ok())
                .unwrap_or(Value::Null)
        };
        match res {
            Ok(resp) => Ok((resp.status(), read(resp))),
            Err(ureq::Error::Status(code, resp)) => Ok((code, read(resp))),
            Err(err) => Err(map_ureq_error(err, &self.base_url, &self.not_answering_message)),
        }
    }

    fn url_for(&self, path: &str) -> String {
        if path.starts_with('/') {
            format!("{}{}", self.base_url, path)
        } else {
            format!("{}/{}", self.base_url, path)
        }
    }

    fn send_and_decode<T: DeserializeOwned>(&self, req: ureq::Request) -> Result<T, DaemonError> {
        match req.call() {
            Ok(resp) => decode_json_response(resp),
            Err(err) => Err(map_ureq_error(
                err,
                &self.base_url,
                &self.not_answering_message,
            )),
        }
    }

    fn send_string_and_decode<T: DeserializeOwned>(
        &self,
        req: ureq::Request,
        payload: &str,
    ) -> Result<T, DaemonError> {
        match req.send_string(payload) {
            Ok(resp) => decode_json_response(resp),
            Err(err) => Err(map_ureq_error(
                err,
                &self.base_url,
                &self.not_answering_message,
            )),
        }
    }
}

fn loopback_origin(base: &str) -> bool {
    let Ok(url) = url::Url::parse(base) else { return false };
    url.scheme() == "http" && url.username().is_empty() && url.password().is_none()
        && url.path() == "/" && url.query().is_none() && url.fragment().is_none()
        && match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        }
}

#[cfg(test)]
#[test]
fn messaging_fallback_requires_a_local_ip() {
    assert!(loopback_origin("http://127.0.0.1:4310"));
    assert!(loopback_origin("http://[::1]:4310"));
    for other in ["http://192.0.2.10:4310", "http://127.0.0.1@example.com", "http://example.com", "http://localhost.example.com", "http://0.0.0.0:4310"] {
        assert!(!loopback_origin(other));
    }
}

fn format_base_url(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("http://[{host}]:{port}")
    } else {
        format!("http://{host}:{port}")
    }
}

fn decode_json_response<T: DeserializeOwned>(resp: ureq::Response) -> Result<T, DaemonError> {
    let text = resp.into_string().map_err(|e| {
        DaemonError::InvalidJson(format!("Could not read response from Eva's daemon: {e}"))
    })?;
    serde_json::from_str(&text).map_err(|e| {
        DaemonError::InvalidJson(format!(
            "Eva's daemon returned an unexpected response ({e})."
        ))
    })
}

fn map_ureq_error(err: ureq::Error, base_url: &str, not_answering_message: &str) -> DaemonError {
    match err {
        ureq::Error::Status(status, resp) => {
            let raw = resp.into_string().unwrap_or_default();
            let parsed: Option<Value> = serde_json::from_str(raw.trim()).ok();
            let json_error = parsed
                .as_ref()
                .and_then(|v| v.get("error"))
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let json_field = parsed
                .as_ref()
                .and_then(|v| v.get("field"))
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            match status {
                401 => DaemonError::Unauthorized,
                403 => match json_error {
                    Some(message) => DaemonError::HttpStatus { status: 403, message },
                    None => DaemonError::Unauthorized,
                },
                404 => DaemonError::NotFound {
                    message: json_error,
                },
                400 => DaemonError::BadRequest {
                    message: json_error.unwrap_or_else(|| "Invalid request.".to_string()),
                    field: json_field,
                },
                409 => DaemonError::Conflict(
                    json_error.unwrap_or_else(|| "Conflict on Eva's daemon.".to_string()),
                ),
                other => DaemonError::HttpStatus {
                    status: other,
                    message: json_error.unwrap_or_else(|| {
                        let trimmed = raw.trim();
                        if trimmed.is_empty() || trimmed.len() > 200 {
                            format!("Eva's daemon returned HTTP {other}.")
                        } else {
                            trimmed.to_string()
                        }
                    }),
                },
            }
        }
        ureq::Error::Transport(transport) => match transport.kind() {
            ureq::ErrorKind::ConnectionFailed | ureq::ErrorKind::Dns => {
                DaemonError::NotRunning(not_answering_message.to_string())
            }
            _ => DaemonError::Transport(format!(
                "Timed out or lost connection while talking to Eva's daemon at {base_url}."
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io;
    use std::path::PathBuf;
    use std::process::ExitCode;
    use std::time::{SystemTime, UNIX_EPOCH};

    use eva_setup::{Platform, CONFIG_FILE_NAME, TOKEN_ENV_KEY};

    use crate::service_cmd::{HealthInfo, HealthStatus, ProcessIdentity};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "eva-daemon-client-{tag}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct StubRuntime {
        health: HealthStatus,
    }

    impl ServiceRuntime for StubRuntime {
        fn probe_health(&self, _host: &str, _port: u16) -> HealthStatus {
            self.health.clone()
        }
        fn verify_eva_d_pid(&self, _pid: u32) -> ProcessIdentity {
            ProcessIdentity::NotRunning
        }
        fn start_again(&self, _stopped: u32) -> Result<(), String> {
            Ok(())
        }
        fn terminate_pid(&self, _pid: u32) -> Result<(), String> {
            Ok(())
        }
        fn follow_system_logs(
            &self,
            _platform: Platform,
            _unit_name: Option<&str>,
            _lines: usize,
        ) -> io::Result<ExitCode> {
            Ok(ExitCode::SUCCESS)
        }
        fn follow_log_file(&self, _log_path: &Path, _lines: usize) -> io::Result<ExitCode> {
            Ok(ExitCode::SUCCESS)
        }
    }

    #[test]
    fn secret_token_debug_is_redacted() {
        let secret = SecretToken::new("canary-secret-token-999".to_string());
        let rendered = format!("{secret:?}");
        assert!(!rendered.contains("canary-secret-token-999"));
        assert!(rendered.contains("redacted"));
    }

    #[test]
    fn refuses_other_copy_before_reading_token() {
        let tmp = TempDir::new("foreign");
        let other_dir = tmp.0.join("other");
        let my_dir = tmp.0.join("mine");
        fs::create_dir_all(&my_dir).unwrap();
        // Deliberately no secrets.env in my_dir: refusal must happen before token read.
        let runtime = StubRuntime {
            health: HealthStatus::Answering(HealthInfo {
                version: Some("0.9.6".into()),
                started_at: None,
                status: Some("ok".into()),
                data_dir: Some(other_dir.display().to_string()),
            }),
        };

        let err = match DaemonClient::connect_for(&runtime, &my_dir) {
            Ok(_) => panic!("expected foreign copy to be refused"),
            Err(e) => e,
        };
        assert!(matches!(err, DaemonError::OtherCopy(_)), "got: {err:?}");
        assert!(err.user_message().contains(OTHER_COPY_MESSAGE));
    }

    #[test]
    fn unreachable_daemon_gives_one_sentence_with_start_command() {
        let tmp = TempDir::new("down");
        let runtime = StubRuntime {
            health: HealthStatus::NotAnswering("connection refused".into()),
        };

        let err = match DaemonClient::connect_for(&runtime, &tmp.0) {
            Ok(_) => panic!("expected not running error"),
            Err(e) => e,
        };
        assert!(matches!(err, DaemonError::NotRunning(_)), "got: {err:?}");
        let msg = err.user_message();
        assert!(msg.contains("eva-d"), "msg: {msg}");
        // This test program is not the `eva` on the PATH, so it is named with its whole path.
        let exe = std::env::current_exe().unwrap().display().to_string();
        let exe = if cfg!(windows) { eva_machines::win_quote(&exe).unwrap() } else { exe };
        assert!(msg.contains(&format!("{exe} setup")), "msg: {msg}");
        assert!(!msg.contains('\n'), "expected one sentence, got: {msg}");
    }

    #[test]
    fn connects_when_this_copy_answers_and_reads_token() {
        let tmp = TempDir::new("ok");
        fs::write(
            tmp.0.join(CONFIG_FILE_NAME),
            "[server]\nbind = \"127.0.0.1:4399\"\n",
        )
        .unwrap();
        fs::write(
            tmp.0.join(TOKEN_FILE_NAME),
            format!("{TOKEN_ENV_KEY}=demo-token-123\n"),
        )
        .unwrap();
        let runtime = StubRuntime {
            health: HealthStatus::Answering(HealthInfo {
                version: Some("0.9.6".into()),
                started_at: None,
                status: Some("ok".into()),
                data_dir: Some(tmp.0.display().to_string()),
            }),
        };

        let client = DaemonClient::connect_for(&runtime, &tmp.0).expect("connect");
        assert_eq!(client.base_url(), "http://127.0.0.1:4399");
    }
}

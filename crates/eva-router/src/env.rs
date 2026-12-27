use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::google_key::GOOGLE_KEY_HEADER;

/// Failure from an HTTP request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpError {
    /// Server responded with a non-2xx HTTP status code.
    Status(u16, String),
    /// Network, timeout, or JSON decoding failure.
    Transport(String),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpError::Status(code, msg) => write!(f, "status code {code}: {msg}"),
            HttpError::Transport(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for HttpError {}

/// HTTP client abstraction so tests can inject fakes without network access.
pub trait HttpClient {
    fn get_json(&self, url: &str, headers: &[(&str, &str)], timeout: Duration) -> Result<Value, HttpError>;
    fn post_json(&self, url: &str, headers: &[(&str, &str)], body: &Value, timeout: Duration) -> Result<Value, HttpError>;
}

/// Production HTTP client backed by `ureq`.
#[derive(Clone, Copy, Debug, Default)]
pub struct UreqHttpClient;

impl HttpClient for UreqHttpClient {
    fn get_json(&self, url: &str, headers: &[(&str, &str)], timeout: Duration) -> Result<Value, HttpError> {
        without_panic(|| {
            let agent = ureq::AgentBuilder::new().timeout(timeout).build();
            let mut req = agent.get(url);
            for (k, v) in headers {
                req = req.set(k, v);
            }
            let resp = req.call().map_err(|e| map_ureq_error(e, headers))?;
            resp.into_json::<Value>().map_err(|e| HttpError::Transport(format!("JSON decode failed: {e}")))
        })
    }

    fn post_json(&self, url: &str, headers: &[(&str, &str)], body: &Value, timeout: Duration) -> Result<Value, HttpError> {
        without_panic(|| {
            let agent = ureq::AgentBuilder::new().redirects(0).try_proxy_from_env(false).timeout(timeout).build();
            let mut req = agent.post(url);
            for (k, v) in headers {
                req = req.set(k, v);
            }
            let resp = req.send_json(body.clone()).map_err(|e| map_ureq_error(e, headers))?;
            resp.into_json::<Value>().map_err(|e| HttpError::Transport(format!("JSON decode failed: {e}")))
        })
    }
}

/// What a request reports when the HTTP library gave up with a panic.
const BROKEN_CONNECTION: &str = "the connection broke while the answer was read";

/// Runs one request so that it always ends in a result.
///
/// `ureq` 2 can panic where it should return an error: when the other side resets the connection
/// just after its answer arrived, macOS refuses the next socket setting and `ureq` stops with
/// "failed to read exact buffer length from stream". A model that breaks off like that must count
/// as unreachable, like any other failed call, so the next model in the order can answer.
fn without_panic<T>(request: impl FnOnce() -> Result<T, HttpError>) -> Result<T, HttpError> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(request)) {
        Ok(result) => result,
        Err(_) => Err(HttpError::Transport(BROKEN_CONNECTION.to_string())),
    }
}

fn map_ureq_error(err: ureq::Error, headers: &[(&str, &str)]) -> HttpError {
    match err {
        ureq::Error::Status(code, resp) => {
            let mut text = resp.into_string().unwrap_or_default();
            // Before the text is cut: nobody would know half a key again.
            for (_, value) in headers.iter().filter(|(name, _)| ["authorization", "x-api-key", GOOGLE_KEY_HEADER].contains(&name.to_ascii_lowercase().as_str())) {
                let secret = value.rsplit(' ').next().unwrap_or_default();
                if secret.len() >= 8 {
                    text = text.replace(secret, "[REDACTED]");
                }
            }
            let detail = if text.trim().is_empty() {
                format!("HTTP {code}")
            } else {
                text.trim().chars().take(240).collect()
            };
            HttpError::Status(code, detail)
        }
        ureq::Error::Transport(t) => HttpError::Transport(t.to_string()),
    }
}

/// Output captured from running a subprocess.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Plain-language message returned when a command-line model lane hits its time limit.
pub fn cli_timeout_message(limit: Duration) -> String {
    let secs = limit.as_secs().max(1);
    format!("The command-line model did not finish within {secs} seconds and was stopped.")
}

/// Plain-language message returned when a program is not on this computer.
pub(crate) fn cli_missing_message(program: &str) -> String {
    format!("{program} was not found on this computer.")
}

/// Subprocess execution abstraction so tests can inject fakes.
pub trait CommandRunner {
    fn run(&self, program: &str, args: &[&str], stdin: Option<&str>, timeout: Duration) -> Result<CommandOutput, String>;

    /// Run a subprocess with an optional time limit (`None` waits without cutting off the child).
    fn run_with_optional_timeout(
        &self,
        program: &str,
        args: &[&str],
        stdin: Option<&str>,
        timeout: Option<Duration>,
    ) -> Result<CommandOutput, String> {
        self.run(program, args, stdin, timeout.unwrap_or(Duration::ZERO))
    }

    /// Run a subprocess with extra environment variables set ONLY for that one child.
    fn run_with_env(
        &self,
        program: &str,
        args: &[&str],
        env: &[(&str, &str)],
        stdin: Option<&str>,
        timeout: Duration,
    ) -> Result<CommandOutput, String> {
        let _ = env;
        self.run(program, args, stdin, timeout)
    }
}

/// Production command runner backed by `std::process::Command`.
#[derive(Clone, Copy, Debug, Default)]
pub struct StdCommandRunner;

impl StdCommandRunner {
    fn prepare_command(
        program: &str,
        args: &[&str],
        extra_env: &[(&str, &str)],
        stdin: Option<&str>,
    ) -> Command {
        let mut cmd = build_command(program);
        crate::without_own_keys(&mut cmd);
        if program == "gcloud" {
            cmd.env(crate::GCLOUD_KEEPS_NO_LOG.0, crate::GCLOUD_KEEPS_NO_LOG.1);
        }
        if extra_env.iter().any(|(k, _)| *k == "GOOGLE_APPLICATION_CREDENTIALS") {
            crate::clear_gcloud_service_account_overrides(&mut cmd);
        }
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        cmd
    }

    fn spawn_and_wait(
        program: &str,
        args: &[&str],
        extra_env: &[(&str, &str)],
        stdin: Option<&str>,
        timeout: Option<Duration>,
    ) -> Result<CommandOutput, String> {
        let mut cmd = Self::prepare_command(program, args, extra_env, stdin);
        let mut child = cmd.spawn().map_err(|e| match e.kind() {
            ErrorKind::NotFound => cli_missing_message(program),
            _ => e.to_string(),
        })?;
        if let Some(input) = stdin {
            if let Some(mut pipe) = child.stdin.take() {
                let _ = pipe.write_all(input.as_bytes());
            }
        }

        let Some(limit) = timeout else {
            let out = child.wait_with_output().map_err(|e| e.to_string())?;
            return Ok(CommandOutput {
                success: out.status.success(),
                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            });
        };

        let stdout_handle = child.stdout.take().map(|mut s| {
            thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = s.read_to_end(&mut buf);
                buf
            })
        });
        let stderr_handle = child.stderr.take().map(|mut s| {
            thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = s.read_to_end(&mut buf);
                buf
            })
        });

        let deadline = Instant::now() + limit;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let stdout = stdout_handle
                        .and_then(|h| h.join().ok())
                        .unwrap_or_default();
                    let stderr = stderr_handle
                        .and_then(|h| h.join().ok())
                        .unwrap_or_default();
                    return Ok(CommandOutput {
                        success: status.success(),
                        stdout: String::from_utf8_lossy(&stdout).into_owned(),
                        stderr: String::from_utf8_lossy(&stderr).into_owned(),
                    });
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        if let Some(h) = stdout_handle {
                            let _ = h.join();
                        }
                        if let Some(h) = stderr_handle {
                            let _ = h.join();
                        }
                        return Err(cli_timeout_message(limit));
                    }
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    thread::sleep(remaining.min(Duration::from_millis(10)));
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e.to_string());
                }
            }
        }
    }
}

impl CommandRunner for StdCommandRunner {
    fn run(&self, program: &str, args: &[&str], stdin: Option<&str>, timeout: Duration) -> Result<CommandOutput, String> {
        Self::spawn_and_wait(program, args, &[], stdin, Some(timeout))
    }

    fn run_with_optional_timeout(
        &self,
        program: &str,
        args: &[&str],
        stdin: Option<&str>,
        timeout: Option<Duration>,
    ) -> Result<CommandOutput, String> {
        Self::spawn_and_wait(program, args, &[], stdin, timeout)
    }

    fn run_with_env(
        &self,
        program: &str,
        args: &[&str],
        env: &[(&str, &str)],
        stdin: Option<&str>,
        timeout: Duration,
    ) -> Result<CommandOutput, String> {
        Self::spawn_and_wait(program, args, env, stdin, Some(timeout))
    }
}

fn build_command(program: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let resolved = resolve_windows_program(program);
        let mut cmd = Command::new(resolved);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        Command::new(program)
    }
}

#[cfg(windows)]
fn resolve_windows_program(program: &str) -> std::path::PathBuf {
    use std::path::{Path, PathBuf};

    let p = Path::new(program);
    if p.components().count() > 1 || p.extension().is_some() {
        return p.to_path_buf();
    }

    let dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();

    let exts = [".exe", ".com", ".cmd", ".bat"];
    for dir in &dirs {
        for ext in exts {
            let candidate = dir.join(format!("{program}{ext}"));
            if candidate.is_file() {
                return candidate;
            }
        }
    }

    p.to_path_buf()
}

/// Clock abstraction so tests can control time without sleeping.
pub trait Clock {
    fn now_ms(&self) -> u64;
}

/// Production clock backed by `std::time::SystemTime`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_error_never_ends_in_the_first_half_of_a_key() {
        let key = "demo-google-key-1234567890";
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", server.local_addr().unwrap());
        let answer = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut heard = Vec::new();
            while !heard.ends_with(b"{}") {
                let mut part = [0; 1024];
                let n = stream.read(&mut part).unwrap();
                heard.extend_from_slice(&part[..n]);
            }
            let body = format!("{} {key}", "x".repeat(228));
            write!(stream, "HTTP/1.1 500 Broken\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let said = UreqHttpClient.post_json(&url, &[(GOOGLE_KEY_HEADER, key)], &serde_json::json!({}), Duration::from_secs(10)).unwrap_err();
        answer.join().unwrap();
        assert!(said.to_string().contains("[REDACTED]") && !said.to_string().contains("demo-"), "{said}");
    }

    #[test]
    fn a_request_that_panics_counts_as_a_failed_call() {
        let broken: Result<Value, HttpError> = without_panic(|| panic!("failed to read exact buffer length from stream"));
        assert_eq!(broken, Err(HttpError::Transport(BROKEN_CONNECTION.to_string())));
    }

    #[test]
    fn a_request_that_ends_normally_keeps_its_result() {
        assert_eq!(without_panic(|| Ok(7)), Ok(7));
        let refused: Result<Value, HttpError> = without_panic(|| Err(HttpError::Status(503, "loading".to_string())));
        assert_eq!(refused, Err(HttpError::Status(503, "loading".to_string())));
    }

    #[test]
    fn service_account_gcloud_clears_only_service_account_child_overrides() {
        let sa_cmd = StdCommandRunner::prepare_command(
            "gcloud",
            &["auth", "application-default", "print-access-token"],
            &[("GOOGLE_APPLICATION_CREDENTIALS", "/home/user/demo-sa.json")],
            None,
        );
        let sa_envs: Vec<_> = sa_cmd.get_envs().collect();
        for var in crate::GCLOUD_SERVICE_ACCOUNT_OVERRIDE_ENVS {
            assert!(
                sa_envs.iter().any(|(k, v)| *k == std::ffi::OsStr::new(var) && v.is_none()),
                "service-account child must remove {var}: {sa_envs:?}"
            );
        }
        assert!(sa_envs.iter().any(|(k, v)| {
            *k == std::ffi::OsStr::new("GOOGLE_APPLICATION_CREDENTIALS")
                && *v == Some(std::ffi::OsStr::new("/home/user/demo-sa.json"))
        }));
        assert!(sa_envs.iter().any(|(k, v)| {
            *k == std::ffi::OsStr::new(crate::GCLOUD_KEEPS_NO_LOG.0)
                && *v == Some(std::ffi::OsStr::new(crate::GCLOUD_KEEPS_NO_LOG.1))
        }));

        // Personal ADC invocation (no GOOGLE_APPLICATION_CREDENTIALS) keeps ambient overrides.
        let adc_cmd = StdCommandRunner::prepare_command(
            "gcloud",
            &["auth", "application-default", "print-access-token"],
            &[],
            None,
        );
        let adc_envs: Vec<_> = adc_cmd.get_envs().collect();
        for var in crate::GCLOUD_SERVICE_ACCOUNT_OVERRIDE_ENVS {
            assert!(
                !adc_envs.iter().any(|(k, v)| *k == std::ffi::OsStr::new(var) && v.is_none()),
                "non-service-account child must not remove {var}: {adc_envs:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn service_account_runner_clears_inherited_overrides_in_isolated_subprocess() {
        const CHILD_MARKER: &str = "EVA_TEST_ROUTER_SA_OVERRIDE_CHILD";
        if std::env::var_os(CHILD_MARKER).is_none() {
            let exe = std::env::current_exe().expect("test binary path");
            let out = Command::new(exe)
                .args([
                    "--exact",
                    "env::tests::service_account_runner_clears_inherited_overrides_in_isolated_subprocess",
                    "--nocapture",
                ])
                .env(CHILD_MARKER, "1")
                .env(crate::GCLOUD_CREDENTIAL_OVERRIDE_ENV, "/home/user/ambient-override.json")
                .env("CLOUDSDK_AUTH_ACCESS_TOKEN_FILE", "/home/user/ambient-token.txt")
                .env("CLOUDSDK_AUTH_IMPERSONATE_SERVICE_ACCOUNT", "other@demo.iam.gserviceaccount.com")
                .output()
                .expect("spawn isolated test subprocess");
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success(),
                "isolated subprocess failed:\nstdout:\n{stdout}\nstderr:\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(stdout.contains("1 passed"), "child did not run the test:\n{stdout}");
            return;
        }

        let probe_script = "printf 'ov=%s|tf=%s|imp=%s|gac=%s' \"$CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE\" \"$CLOUDSDK_AUTH_ACCESS_TOKEN_FILE\" \"$CLOUDSDK_AUTH_IMPERSONATE_SERVICE_ACCOUNT\" \"$GOOGLE_APPLICATION_CREDENTIALS\"";
        let sa_out = StdCommandRunner
            .run_with_env(
                "sh",
                &["-c", probe_script],
                &[("GOOGLE_APPLICATION_CREDENTIALS", "/home/user/demo-sa.json")],
                None,
                Duration::from_secs(5),
            )
            .unwrap();
        assert!(sa_out.success);
        assert_eq!(sa_out.stdout, "ov=|tf=|imp=|gac=/home/user/demo-sa.json");

        let plain_out = StdCommandRunner
            .run("sh", &["-c", probe_script], None, Duration::from_secs(5))
            .unwrap();
        assert!(plain_out.success);
        assert_eq!(
            plain_out.stdout,
            "ov=/home/user/ambient-override.json|tf=/home/user/ambient-token.txt|imp=other@demo.iam.gserviceaccount.com|gac="
        );
    }
}

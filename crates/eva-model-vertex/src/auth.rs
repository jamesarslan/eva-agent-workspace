//! Google access token abstraction and `gcloud` CLI token source.
//!
//! Eva never reads credential files itself, never copies tokens to disk, and never
//! logs or prints token values. One token is kept in memory for at most five minutes
//! inside the running process and dropped immediately if the server rejects it with 401.

use std::fmt;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use crate::error::{GCLOUD_MISSING_MESSAGE, REAUTH_MESSAGE};

/// Default timeout for invoking `gcloud auth application-default print-access-token`.
pub const DEFAULT_GCLOUD_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum lifetime of an in-memory cached access token (5 minutes).
pub const DEFAULT_TOKEN_TTL: Duration = Duration::from_secs(5 * 60);

/// An opaque Google OAuth2 access token.
///
/// Its value is never printed in `Debug` output, it does not implement `Display`,
/// and it is not serialisable.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken {
    value: String,
}

impl AccessToken {
    /// Wrap a raw access token string.
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
        }
    }

    /// Borrow the raw token value for attaching to an HTTP `Authorization` header.
    pub(crate) fn as_str(&self) -> &str {
        &self.value
    }

    /// Returns `true` if the token is empty.
    pub fn is_empty(&self) -> bool {
        self.value.is_empty()
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken([REDACTED])")
    }
}

/// Errors returned by a [`TokenSource`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenError {
    /// The Google sign-in has expired or is missing; the user needs to sign in again.
    AuthExpired,
    /// The token command could not be started (e.g. `gcloud` not installed).
    CommandNotFound(String),
    /// The token command did not finish within its timeout.
    Timeout(Duration),
    /// The token command failed for another reason.
    Failed(String),
}

impl TokenError {
    /// Returns `true` when the user needs to sign in again with Google's tool.
    pub fn is_reauth_required(&self) -> bool {
        matches!(self, TokenError::AuthExpired)
    }
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TokenError::AuthExpired => f.write_str(REAUTH_MESSAGE),
            TokenError::CommandNotFound(_) => f.write_str(GCLOUD_MISSING_MESSAGE),
            TokenError::Timeout(dur) => write!(
                f,
                "Google sign-in tool (`gcloud`) timed out after {} seconds",
                dur.as_secs()
            ),
            TokenError::Failed(msg) => write!(f, "failed to get Google access token: {msg}"),
        }
    }
}

impl std::error::Error for TokenError {}

/// Source of short-lived Google access tokens.
pub trait TokenSource: Send + Sync {
    /// Return a fresh access token for a single request.
    fn access_token(&self) -> Result<AccessToken, TokenError>;

    /// Notify the source that a token was rejected (e.g. HTTP 401 from Vertex AI).
    fn invalidate(&self) {}
}

struct CachedToken {
    token: AccessToken,
    fetched_at: Instant,
}

/// Fetches Google Application Default Credentials access tokens by invoking
/// `gcloud auth application-default print-access-token` directly (no shell).
///
/// Keeps at most one token in memory for up to [`DEFAULT_TOKEN_TTL`] (5 minutes),
/// never writes it to disk, never includes it in debug/log/error output, and drops it
/// immediately when [`TokenSource::invalidate`] is called.
pub struct GcloudTokenSource {
    program: String,
    timeout: Duration,
    ttl: Duration,
    cache: Mutex<Option<CachedToken>>,
}

impl Default for GcloudTokenSource {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for GcloudTokenSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GcloudTokenSource")
            .field("program", &self.program)
            .field("timeout", &self.timeout)
            .field("ttl", &self.ttl)
            .finish()
    }
}

impl GcloudTokenSource {
    /// Create a token source using `gcloud` on `PATH` with default timeout (10s)
    /// and in-memory cache lifetime (5 minutes).
    pub fn new() -> Self {
        Self {
            program: "gcloud".to_string(),
            timeout: DEFAULT_GCLOUD_TIMEOUT,
            ttl: DEFAULT_TOKEN_TTL,
            cache: Mutex::new(None),
        }
    }

    /// Override the `gcloud` executable path.
    pub fn with_program(mut self, program: impl Into<String>) -> Self {
        self.program = program.into();
        self
    }

    /// Override the subprocess timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Override the in-memory cache lifetime (capped at [`DEFAULT_TOKEN_TTL`], 5 minutes).
    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl.min(DEFAULT_TOKEN_TTL);
        self
    }

    fn fetch_fresh(&self) -> Result<AccessToken, TokenError> {
        let mut cmd = build_gcloud_command(&self.program);
        let mut child = cmd
            .args(["auth", "application-default", "print-access-token"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    TokenError::CommandNotFound(err.to_string())
                } else {
                    TokenError::Failed(err.to_string())
                }
            })?;

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        let stdout_handle = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut out) = stdout_pipe {
                let _ = out.read_to_end(&mut buf);
            }
            buf
        });
        let stderr_handle = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut err) = stderr_pipe {
                let _ = err.read_to_end(&mut buf);
            }
            buf
        });

        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = stdout_handle.join();
                        let _ = stderr_handle.join();
                        return Err(TokenError::Timeout(self.timeout));
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(TokenError::Failed(err.to_string()));
                }
            }
        };

        let stdout_bytes = stdout_handle.join().unwrap_or_default();
        let stderr_bytes = stderr_handle.join().unwrap_or_default();

        if status.success() {
            let token = String::from_utf8_lossy(&stdout_bytes).trim().to_string();
            if !token.is_empty() {
                return Ok(AccessToken::new(token));
            }
            return Err(TokenError::Failed(
                "gcloud returned an empty access token".to_string(),
            ));
        }

        let stderr_text = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
        if looks_like_reauth_error(&stderr_text) {
            return Err(TokenError::AuthExpired);
        }

        let summary: String = if stderr_text.is_empty() {
            format!("gcloud exited with status {status}")
        } else {
            stderr_text.chars().take(240).collect()
        };
        Err(TokenError::Failed(summary))
    }
}

impl TokenSource for GcloudTokenSource {
    fn access_token(&self) -> Result<AccessToken, TokenError> {
        if !self.ttl.is_zero() {
            let guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = guard.as_ref() {
                if cached.fetched_at.elapsed() < self.ttl {
                    return Ok(cached.token.clone());
                }
            }
        }

        match self.fetch_fresh() {
            Ok(token) => {
                let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
                if !self.ttl.is_zero() {
                    *guard = Some(CachedToken {
                        token: token.clone(),
                        fetched_at: Instant::now(),
                    });
                } else {
                    *guard = None;
                }
                Ok(token)
            }
            Err(err) => {
                let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
                *guard = None;
                Err(err)
            }
        }
    }

    fn invalidate(&self) {
        let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }
}

/// Classify `gcloud` stderr output as an expired or missing sign-in.
pub(crate) fn looks_like_reauth_error(stderr: &str) -> bool {
    let low = stderr.to_ascii_lowercase();
    low.contains("invalid_rapt")
        || low.contains("invalid_grant")
        || low.contains("reauth")
        || low.contains("expired")
        || low.contains("could not automatically determine credentials")
        || low.contains("unauthenticated")
        || low.contains("login")
}

/// Build a `Command` for `gcloud` (or a custom test binary), resolving `.exe`/`.com`/`.cmd`/`.bat`
/// on Windows via `PATH` and hiding the console window.
fn build_gcloud_command(program: &str) -> Command {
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

    // Prefer native executables first, then batch wrappers (.cmd/.bat) which Windows Cloud SDK installs.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_token_debug_is_redacted() {
        let secret = "test-sentinel-token-value-12345";
        let token = AccessToken::new(secret);
        let dbg = format!("{token:?}");
        assert_eq!(dbg, "AccessToken([REDACTED])");
        assert!(!dbg.contains(secret));
    }

    #[test]
    fn reauth_stderr_classification() {
        assert!(looks_like_reauth_error("ERROR: (gcloud.auth.application-default.print-access-token) Reauthentication is needed. Please run `gcloud auth application-default login`"));
        assert!(looks_like_reauth_error("invalid_grant: Token has been expired or revoked."));
        assert!(looks_like_reauth_error("Could not automatically determine credentials."));
        assert!(!looks_like_reauth_error("network unreachable"));
    }

    #[test]
    fn ttl_is_capped_at_five_minutes() {
        let src = GcloudTokenSource::new().with_ttl(Duration::from_secs(3600));
        assert_eq!(src.ttl, DEFAULT_TOKEN_TTL);
        assert_eq!(DEFAULT_TOKEN_TTL, Duration::from_secs(300));
    }

    #[cfg(unix)]
    #[test]
    fn caches_in_memory_expires_and_invalidates_without_leaking_token() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "eva-vertex-auth-cache-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let counter_file = dir.join("count");
        let script = dir.join("fake-gcloud");
        let body = format!(
            "#!/bin/sh\nc=0\nif [ -f \"{0}\" ]; then c=$(cat \"{0}\"); fi\nc=$((c + 1))\necho \"$c\" > \"{0}\"\necho \"secret-cached-tok-$c\"\n",
            counter_file.display()
        );
        fs::write(&script, body).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let src = GcloudTokenSource::new()
            .with_program(script.to_string_lossy().into_owned())
            .with_ttl(Duration::from_secs(60));

        let t1 = src.access_token().unwrap();
        let t2 = src.access_token().unwrap();
        assert_eq!(t1, t2);
        assert_eq!(fs::read_to_string(&counter_file).unwrap().trim(), "1");

        // Debug output must never leak the cached token.
        let dbg = format!("{src:?}");
        assert!(!dbg.contains("secret-cached-tok-1"));

        // Invalidate drops the cached token immediately.
        src.invalidate();
        let t3 = src.access_token().unwrap();
        assert_ne!(t1, t3);
        assert_eq!(fs::read_to_string(&counter_file).unwrap().trim(), "2");

        // Short TTL expires and re-fetches.
        let short_src = GcloudTokenSource::new()
            .with_program(script.to_string_lossy().into_owned())
            .with_ttl(Duration::from_millis(30));
        let s1 = short_src.access_token().unwrap();
        thread::sleep(Duration::from_millis(50));
        let s2 = short_src.access_token().unwrap();
        assert_ne!(s1, s2);
        assert_eq!(fs::read_to_string(&counter_file).unwrap().trim(), "4");

        let _ = fs::remove_dir_all(&dir);
    }
}

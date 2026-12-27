//! Server-local Unix socket (v0.9.2) and the `eva-d evidence-check` client.
//!
//! eva-d also listens on `<EVA_HOME>/run/eva.sock` (folder 0700, socket 0600). Only the routes of
//! `build_local_router` are served there, without a bearer token: the file permission is
//! the check (only the owner's processes on this machine can connect). What one of Eva's agents
//! started is such a process too, so `caller` keeps it from changing her. Loopback TCP gets no such
//! exemption, because the Cloudflare tunnel reaches eva-d from loopback too.

#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{json, Value};

use crate::config::default_data_dir;

/// Conservative platform byte limit for `sockaddr_un.sun_path` (macOS is 104, Linux is 108).
#[cfg(all(unix, target_os = "macos"))]
const MAX_SOCKET_PATH_BYTES: usize = 100;
#[cfg(all(unix, not(target_os = "macos")))]
const MAX_SOCKET_PATH_BYTES: usize = 104;

#[cfg(unix)]
pub type LocalListener = tokio::net::UnixListener;

#[cfg(not(unix))]
pub struct LocalListener;

/// `<EVA_HOME>/run/eva.sock`, resolved exactly like the daemon's data folder.
pub fn socket_path() -> PathBuf {
    default_data_dir().join("run").join("eva.sock")
}

/// Companion pointer file written in `<EVA_HOME>/run/` when the socket had to be placed
/// in a shorter private folder due to the platform `SUN_LEN` limit.
pub fn pointer_path(requested: &Path) -> PathBuf {
    let name = requested
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("eva.sock");
    requested.with_file_name(format!("{name}.path"))
}

/// Resolve the actual socket path for `requested`, following its `.path` pointer file if present.
pub fn resolve_socket_path(requested: &Path) -> PathBuf {
    let ptr = pointer_path(requested);
    if let Ok(raw) = std::fs::read_to_string(&ptr) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    requested.to_path_buf()
}

#[cfg(unix)]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(unix)]
fn short_fallback_socket_path(requested: &Path) -> PathBuf {
    let data_dir = requested
        .parent()
        .and_then(Path::parent)
        .unwrap_or(requested);
    let hash = fnv1a_64(data_dir.as_os_str().as_encoded_bytes());
    let dir_name = format!("eva-{hash:016x}");

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed));
        }
    }
    candidates.push(std::env::temp_dir());
    candidates.push(PathBuf::from("/tmp"));

    for base in candidates {
        let candidate = base.join(&dir_name).join("eva.sock");
        if candidate.as_os_str().as_encoded_bytes().len() <= MAX_SOCKET_PATH_BYTES {
            return candidate;
        }
    }
    PathBuf::from("/tmp").join(dir_name).join("eva.sock")
}

/// Binds the socket: folder created (0700), a stale socket file from an earlier run removed, a
/// live one (another eva-d on the same `EVA_HOME`) left alone, the socket made 0600.
///
/// When `path` exceeds the platform `SUN_LEN` limit, places the socket in an owner-only (`0700`)
/// short folder under the system runtime/temp directory named from a hash of the data folder, and
/// writes a pointer file next to `path` (`eva.sock.path`) recording the real location.
#[cfg(unix)]
pub fn bind(path: &Path) -> Result<Option<LocalListener>, String> {
    bind_with_limit(path, MAX_SOCKET_PATH_BYTES).map(Some)
}

#[cfg(not(unix))]
pub fn bind(_path: &Path) -> Result<Option<LocalListener>, String> {
    Ok(None)
}

/// Process-wide lock around `libc::umask` so concurrent binds cannot race on the file-creation mask.
#[cfg(unix)]
static UMASK_LOCK: Mutex<()> = Mutex::new(());

/// Exclude group and others from the moment of bind. The mask is process-wide, so preserve
/// owner search permission on directories created by other threads. The socket itself is set
/// to 0600 before returning the listener.
#[cfg(unix)]
struct UmaskGuard {
    prev: libc::mode_t,
    _lock: MutexGuard<'static, ()>,
}

#[cfg(unix)]
impl UmaskGuard {
    fn owner_only_files() -> Self {
        let lock = UMASK_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        // SAFETY: `libc::umask` is an async-signal-safe POSIX syscall that only updates the
        // process file-creation mask; serialized across threads by `UMASK_LOCK` and restored in Drop.
        let prev = unsafe { libc::umask(0o077 as libc::mode_t) };
        Self { prev, _lock: lock }
    }
}

#[cfg(unix)]
impl Drop for UmaskGuard {
    fn drop(&mut self) {
        // SAFETY: Restores the exact mask returned by the matching `libc::umask` call while
        // `self._lock` is still held.
        unsafe {
            libc::umask(self.prev);
        }
    }
}

#[cfg(unix)]
fn bind_with_limit(path: &Path, max_bytes: usize) -> Result<tokio::net::UnixListener, String> {
    let req_dir = path.parent().ok_or("socket path has no folder")?;
    std::fs::create_dir_all(req_dir)
        .map_err(|e| format!("could not create {}: {e}", req_dir.display()))?;
    std::fs::set_permissions(req_dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("could not set 0700 on {}: {e}", req_dir.display()))?;

    let ptr = pointer_path(path);
    let too_long = path.as_os_str().as_encoded_bytes().len() > max_bytes;
    let actual_path = if too_long {
        short_fallback_socket_path(path)
    } else {
        let _ = std::fs::remove_file(&ptr);
        path.to_path_buf()
    };

    let bind_dir = actual_path.parent().ok_or("socket path has no folder")?;
    std::fs::create_dir_all(bind_dir)
        .map_err(|e| format!("could not create {}: {e}", bind_dir.display()))?;
    std::fs::set_permissions(bind_dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("could not set 0700 on {}: {e}", bind_dir.display()))?;

    if let Ok(meta) = std::fs::symlink_metadata(&actual_path) {
        if !meta.file_type().is_socket() {
            return Err(format!("{} exists and is not a socket; leaving it alone", actual_path.display()));
        }
        if UnixStream::connect(&actual_path).is_ok() {
            return Err(format!("another process is already listening on {}", actual_path.display()));
        }
        std::fs::remove_file(&actual_path)
            .map_err(|e| format!("could not remove the stale socket {}: {e}", actual_path.display()))?;
    }
    let std_listener = {
        let _umask = UmaskGuard::owner_only_files();
        std::os::unix::net::UnixListener::bind(&actual_path)
            .map_err(|e| format!("could not bind {}: {e}", actual_path.display()))?
    };
    std::fs::set_permissions(&actual_path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("could not set 0600 on {}: {e}", actual_path.display()))?;

    if too_long {
        std::fs::write(&ptr, format!("{}\n", actual_path.display()))
            .map_err(|e| format!("could not write socket pointer {}: {e}", ptr.display()))?;
        std::fs::set_permissions(&ptr, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("could not set 0600 on {}: {e}", ptr.display()))?;
    }
    verify_owner_only(&actual_path)?;

    std_listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    tokio::net::UnixListener::from_std(std_listener).map_err(|e| e.to_string())
}

/// Verify that `path` exists, is a Unix socket, and cannot be opened by group or others (`mode & 0o077 == 0`).
#[cfg(unix)]
pub fn verify_owner_only(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("could not stat socket {}: {e}", path.display()))?;
    if !meta.file_type().is_socket() {
        return Err(format!("{} is not a Unix socket", path.display()));
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(format!(
            "refusing to serve on {}: socket file is open to others (mode {:04o}; expected owner-only 0600)",
            path.display(),
            mode
        ));
    }
    Ok(())
}

#[cfg(all(not(unix), test))]
pub fn verify_owner_only(_path: &Path) -> Result<(), String> {
    Err("local Unix socket is not supported on this platform".into())
}

/// Serve `app` on `listener` only if the socket file at `actual_path` is owner-only (`0600`).
#[cfg(unix)]
pub async fn serve(
    listener: LocalListener,
    actual_path: &Path,
    app: axum::Router,
) -> Result<(), String> {
    verify_owner_only(actual_path)?;
    axum::serve(listener, app.into_make_service_with_connect_info::<crate::caller::Peer>())
        .await
        .map_err(|e| e.to_string())
}

#[cfg(not(unix))]
pub async fn serve(
    _listener: LocalListener,
    _actual_path: &Path,
    _app: axum::Router,
) -> Result<(), String> {
    Ok(())
}

/// On SIGTERM / SIGINT: finish `before`, remove the file (and any pointer file) of a socket that is
/// open, then exit.
#[cfg(unix)]
pub fn remove_on_shutdown(path: Option<PathBuf>, before: impl std::future::Future<Output = ()> + Send + 'static) {
    tokio::spawn(async move {
        use tokio::signal::unix::{signal, SignalKind};
        let (Ok(mut term), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) else { return };
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
        before.await;
        if let Some(path) = path {
            let actual = resolve_socket_path(&path);
            let _ = std::fs::remove_file(&actual);
            let _ = std::fs::remove_file(pointer_path(&path));
            if actual != path {
                let _ = std::fs::remove_file(&path);
            }
        }
        std::process::exit(0);
    });
}

#[cfg(not(unix))]
pub fn remove_on_shutdown(_path: Option<PathBuf>, _before: impl std::future::Future<Output = ()> + Send + 'static) {}

// ------------------------------------------------------------------------------------------------
// `eva-d evidence-check`
// ------------------------------------------------------------------------------------------------

pub const HELP: &str = "eva-d evidence-check — run Eva's evidence gate from this server, no token needed.

Usage:
  eva-d evidence-check --title <text> [--artifact-file <file>] [--log-file <file>]
                       [--message-file <file>] [--run-id <run id>]

  --title          What is being checked (required).
  --artifact-file  The diff or artifact to check.
  --log-file       The execution log or test output that proves the claim.
  --message-file   The message you intend to send (email, Slack, PR text).
  --run-id         The Workbench run this check belongs to. Defaults to $WB_RUN_ID when set;
                   without it, Eva links the check to the run that is running, if exactly one is.

Talks to eva-d over its local socket <EVA_HOME>/run/eva.sock (EVA_HOME defaults to ~/.eva-runtime).
Prints the verdict as JSON. Exit status: 0 SAFE, 1 WARN, 2 BLOCK, 3 could not check.
Each file may be at most 1 MB.";

const FILE_LIMIT: u64 = 1024 * 1024;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct CliArgs {
    pub title: String,
    pub artifact_file: Option<String>,
    pub log_file: Option<String>,
    pub message_file: Option<String>,
    pub run_id: Option<String>,
    pub help: bool,
}

pub fn parse_args(args: &[String], env_run_id: Option<String>) -> Result<CliArgs, String> {
    let mut a = CliArgs::default();
    let mut i = 0;
    while i < args.len() {
        let (flag, inline) = match args[i].split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (args[i].clone(), None),
        };
        if flag == "--help" || flag == "-h" {
            a.help = true;
            i += 1;
            continue;
        }
        let value = match inline {
            Some(v) => v,
            None => {
                i += 1;
                args.get(i).cloned().ok_or_else(|| format!("{flag} needs a value"))?
            }
        };
        match flag.as_str() {
            "--title" => a.title = value,
            "--artifact-file" => a.artifact_file = Some(value),
            "--log-file" => a.log_file = Some(value),
            "--message-file" => a.message_file = Some(value),
            "--run-id" => a.run_id = Some(value),
            other => return Err(format!("unknown option {other} (see --help)")),
        }
        i += 1;
    }
    if a.run_id.as_deref().is_none_or(|r| r.trim().is_empty()) {
        a.run_id = env_run_id.filter(|r| !r.trim().is_empty());
    }
    if !a.help && a.title.trim().is_empty() {
        return Err("--title is required (see --help)".into());
    }
    Ok(a)
}

fn read_input(path: &Option<String>) -> Result<String, String> {
    let Some(p) = path else { return Ok(String::new()) };
    let meta = std::fs::metadata(p).map_err(|e| format!("cannot read {p}: {e}"))?;
    if meta.len() > FILE_LIMIT {
        return Err(format!("{p} is larger than 1 MB"));
    }
    let bytes = std::fs::read(p).map_err(|e| format!("cannot read {p}: {e}"))?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

/// Minimal HTTP/1.1 exchange over the socket: (status, body).
#[cfg(unix)]
pub fn http_over_socket(path: &Path, method: &str, target: &str, body: Option<&str>, timeout: Duration) -> Result<(u16, String), String> {
    let actual = resolve_socket_path(path);
    let mut s = UnixStream::connect(&actual).map_err(|e| format!("cannot connect to {}: {e}", actual.display()))?;
    s.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(Duration::from_secs(30))).map_err(|e| e.to_string())?;
    let b = body.unwrap_or("");
    let req = format!(
        "{method} {target} HTTP/1.1\r\nHost: eva\r\nUser-Agent: eva-d-evidence-check\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
        b.len()
    );
    s.write_all(req.as_bytes()).map_err(|e| format!("sending failed: {e}"))?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(|e| format!("no answer: {e}"))?;
    parse_response(&raw)
}

#[cfg(not(unix))]
pub fn http_over_socket(
    _path: &Path,
    _method: &str,
    _target: &str,
    _body: Option<&str>,
    _timeout: Duration,
) -> Result<(u16, String), String> {
    Err("local Unix socket is not supported on this platform".into())
}

#[cfg(any(unix, test))]
pub fn parse_response(raw: &[u8]) -> Result<(u16, String), String> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("incomplete answer")?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let mut body = raw[split + 4..].to_vec();
    let status = head.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse::<u16>().ok()).ok_or("bad status line")?;
    if head.lines().any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked")) {
        let mut out = Vec::new();
        let mut rest = &body[..];
        loop {
            let Some(eol) = rest.windows(2).position(|w| w == b"\r\n") else { break };
            let size = usize::from_str_radix(String::from_utf8_lossy(&rest[..eol]).split(';').next().unwrap_or("").trim(), 16).map_err(|_| "bad chunk")?;
            if size == 0 {
                break;
            }
            let start = eol + 2;
            if rest.len() < start + size {
                return Err("truncated chunk".into());
            }
            out.extend_from_slice(&rest[start..start + size]);
            rest = &rest[(start + size + 2).min(rest.len())..];
        }
        body = out;
    }
    Ok((status, String::from_utf8_lossy(&body).to_string()))
}

pub fn exit_code_for(verdict: &str) -> i32 {
    match verdict {
        "SAFE" => 0,
        "WARN" => 1,
        "BLOCK" => 2,
        _ => 3,
    }
}

/// Runs the subcommand; returns the process exit status.
pub fn evidence_check_cli(args: &[String]) -> i32 {
    let a = match parse_args(args, std::env::var("WB_RUN_ID").ok()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("eva-d evidence-check: {e}");
            return 3;
        }
    };
    if a.help {
        println!("{HELP}");
        return 0;
    }
    let read = |p: &Option<String>| read_input(p);
    let (artifact, log, message) = match (read(&a.artifact_file), read(&a.log_file), read(&a.message_file)) {
        (Ok(x), Ok(y), Ok(z)) => (x, y, z),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
            eprintln!("eva-d evidence-check: {e}");
            return 3;
        }
    };
    let body = json!({
        "title": a.title,
        "diff_or_artifact": artifact,
        "execution_log": log,
        "proposed_message": message,
        "run_id": a.run_id,
    })
    .to_string();
    let configured = socket_path();
    let path = resolve_socket_path(&configured);
    if !path.exists() {
        eprintln!(
            "eva-d evidence-check: Eva's local socket {} does not exist (is eva-d running with [server] local_socket = true and the same EVA_HOME?)",
            path.display()
        );
        return 3;
    }
    match http_over_socket(&path, "POST", "/api/evidence/check", Some(&body), Duration::from_secs(900)) {
        Ok((200, text)) => {
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or(text));
            exit_code_for(v["result"]["verdict"].as_str().unwrap_or(""))
        }
        Ok((code, text)) => {
            eprintln!("eva-d evidence-check: eva-d answered {code}: {}", text.chars().take(400).collect::<String>());
            3
        }
        Err(e) => {
            eprintln!("eva-d evidence-check: {e}");
            3
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn args_parse_with_env_default_and_errors() {
        let a = parse_args(&s(&["--title", "Ship it", "--log-file=/tmp/l", "--artifact-file", "/tmp/a"]), Some("run-x".into())).unwrap();
        assert_eq!(a.title, "Ship it");
        assert_eq!(a.log_file.as_deref(), Some("/tmp/l"));
        assert_eq!(a.artifact_file.as_deref(), Some("/tmp/a"));
        assert_eq!(a.run_id.as_deref(), Some("run-x"), "WB_RUN_ID is the default");
        let b = parse_args(&s(&["--title", "t", "--run-id", "run-y"]), Some("run-x".into())).unwrap();
        assert_eq!(b.run_id.as_deref(), Some("run-y"), "an explicit --run-id wins");
        assert!(parse_args(&s(&["--log-file", "x"]), None).unwrap_err().contains("--title"));
        assert!(parse_args(&s(&["--title"]), None).is_err());
        assert!(parse_args(&s(&["--title", "t", "--bogus", "1"]), None).is_err());
        assert!(parse_args(&s(&["--help"]), None).unwrap().help);
    }

    #[test]
    fn response_parsing_plain_and_chunked() {
        let plain = b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 11\r\n\r\n{\"ok\":true}";
        assert_eq!(parse_response(plain).unwrap(), (200, "{\"ok\":true}".to_string()));
        let chunked = b"HTTP/1.1 401 Unauthorized\r\ntransfer-encoding: chunked\r\n\r\n5\r\n{\"a\":\r\n3\r\n12}\r\n0\r\n\r\n";
        assert_eq!(parse_response(chunked).unwrap(), (401, "{\"a\":12}".to_string()));
        assert!(parse_response(b"garbage").is_err());
    }

    #[test]
    fn verdict_exit_codes() {
        assert_eq!([exit_code_for("SAFE"), exit_code_for("WARN"), exit_code_for("BLOCK"), exit_code_for("")], [0, 1, 2, 3]);
    }

    #[cfg(unix)]
    #[test]
    fn socket_mask_keeps_unrelated_directories_traversable() {
        let dir = std::env::temp_dir().join(format!("eva-staged-{}", uuid::Uuid::new_v4().simple()));
        // Recreate a mkdir that lands inside the process-wide bind window without racing threads.
        {
            let _umask = UmaskGuard::owner_only_files();
            std::fs::create_dir(&dir).unwrap();
        }
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir(&dir).unwrap();
        assert_eq!(mode, 0o700, "the owner must be able to create files inside");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bind_sets_modes_replaces_stale_and_respects_live_sockets() {
        let dir = std::env::temp_dir().join(format!("eva-sock-{}", uuid::Uuid::new_v4().simple()));
        let path = dir.join("run").join("eva.sock");
        let expected_actual = if path.as_os_str().as_encoded_bytes().len() > MAX_SOCKET_PATH_BYTES {
            short_fallback_socket_path(&path)
        } else {
            path.clone()
        };
        // A stale socket file (nobody listening) is replaced.
        std::fs::create_dir_all(expected_actual.parent().unwrap()).unwrap();
        drop(std::os::unix::net::UnixListener::bind(&expected_actual).unwrap());
        assert!(expected_actual.exists());
        // A program that another test starts at this moment may hold the closed socket for a while.
        for _ in 0..500 {
            if UnixStream::connect(&expected_actual).is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let l = bind(&path).unwrap().unwrap();
        let actual = resolve_socket_path(&path);
        assert_eq!(actual, expected_actual);
        assert_eq!(
            std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(actual.parent().unwrap()).unwrap().permissions().mode() & 0o777,
            0o700
        );
        // Follow any symlink/pointer and check the real socket's mode on every platform.
        assert_eq!(
            std::fs::metadata(&actual).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // A live one is left alone.
        let err = bind(&path).unwrap_err();
        assert!(err.contains("already listening"), "{err}");
        drop(l);

        // A regular file in its place is never deleted.
        std::fs::remove_file(&actual).unwrap();
        std::fs::write(&actual, b"x").unwrap();
        assert!(bind(&path).unwrap_err().contains("not a socket"));
        assert!(actual.is_file());

        let _ = std::fs::remove_file(&actual);
        if actual != path {
            let _ = std::fs::remove_dir(actual.parent().unwrap());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bind_uses_short_fallback_and_pointer_when_path_exceeds_sun_len() {
        let root = std::env::temp_dir().join(format!(
            "eva-long-sock-{}-{}",
            "segment-with-long-name-".repeat(4),
            uuid::Uuid::new_v4().simple()
        ));
        let requested = root.join("run").join("eva.sock");
        assert!(
            requested.as_os_str().as_encoded_bytes().len() > MAX_SOCKET_PATH_BYTES,
            "test path must exceed platform socket limit: {}",
            requested.display()
        );

        let listener = bind(&requested).expect("long socket path should fall back to short private folder").unwrap();
        let ptr = pointer_path(&requested);
        assert!(ptr.is_file(), "pointer file should exist at {}", ptr.display());
        assert_eq!(std::fs::metadata(&ptr).unwrap().permissions().mode() & 0o777, 0o600);

        let actual = resolve_socket_path(&requested);
        assert_ne!(actual, requested);
        assert!(actual.as_os_str().as_encoded_bytes().len() <= MAX_SOCKET_PATH_BYTES);
        assert_eq!(
            std::fs::metadata(actual.parent().unwrap()).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::symlink_metadata(&actual).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // Verify a client using the requested path connects through the pointer file.
        let srv = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf).await;
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}")
                .await;
        });

        let req_clone = requested.clone();
        let (code, body) = tokio::task::spawn_blocking(move || {
            http_over_socket(&req_clone, "GET", "/api/health", None, Duration::from_secs(5)).unwrap()
        })
        .await
        .unwrap();
        srv.await.unwrap();
        assert_eq!(code, 200);
        assert_eq!(body, "{\"ok\":true}");

        let _ = std::fs::remove_file(&actual);
        let _ = std::fs::remove_dir(actual.parent().unwrap());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn serve_refuses_socket_file_open_to_others() {
        let dir = std::env::temp_dir().join(format!("eva-sock-perm-{}", uuid::Uuid::new_v4().simple()));
        let path = dir.join("run").join("eva.sock");
        let listener = bind(&path).unwrap().unwrap();
        let actual = resolve_socket_path(&path);

        // Owner-only 0600 passes verification.
        verify_owner_only(&actual).expect("0600 socket should pass");

        // Group-readable or world-readable socket file is refused by serve().
        for bad_mode in [0o660, 0o644, 0o666] {
            std::fs::set_permissions(&actual, std::fs::Permissions::from_mode(bad_mode)).unwrap();
            let err = verify_owner_only(&actual).unwrap_err();
            assert!(err.contains("open to others"), "mode {bad_mode:04o}: {err}");
        }
        std::fs::set_permissions(&actual, std::fs::Permissions::from_mode(0o644)).unwrap();
        let err = serve(listener, &actual, axum::Router::new()).await.unwrap_err();
        assert!(err.contains("open to others"), "{err}");

        let _ = std::fs::remove_file(&actual);
        if actual != path {
            let _ = std::fs::remove_dir(actual.parent().unwrap());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(unix))]
    #[test]
    fn bind_returns_none_on_non_unix_platforms() {
        let dir = std::env::temp_dir().join(format!("eva-sock-win-{}", uuid::Uuid::new_v4().simple()));
        let path = dir.join("run").join("eva.sock");
        assert!(bind(&path).expect("non-unix bind is a no-op").is_none());
        assert!(verify_owner_only(&path).is_err());
    }
}

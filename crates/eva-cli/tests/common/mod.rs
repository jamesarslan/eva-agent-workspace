#![allow(dead_code)]

use std::fs;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How long a stand-in server waits for the command to connect. It must not give up before the
/// command itself does ([`DEFAULT_CMD_TIMEOUT`]), or a slow start on a busy machine looks like a
/// refused connection.
pub const DEFAULT_ACCEPT_TIMEOUT: Duration = Duration::from_secs(20);
pub const DEFAULT_CMD_TIMEOUT: Duration = Duration::from_secs(20);
pub const DEFAULT_IO_TIMEOUT: Duration = Duration::from_secs(3);

/// Accept a single TCP connection on `listener` within `timeout`.
///
/// Sets the listener to non-blocking mode and polls until a client connects or `timeout`
/// elapses. Accepted streams are switched back to blocking mode with bounded read/write
/// timeouts so stand-in test server threads are guaranteed to terminate.
pub fn accept_with_timeout(listener: &TcpListener, timeout: Duration) -> Option<TcpStream> {
    let _ = listener.set_nonblocking(true);
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(DEFAULT_IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(DEFAULT_IO_TIMEOUT));
                return Some(stream);
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return None;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

/// [`accept_with_timeout`] for a stand-in model server that answers from a list. `eva run` and
/// `eva chat` first ask a server on this computer which window it has loaded. This one does not
/// say, and the question does not use up an answer.
pub fn accept_model_request(listener: &TcpListener, timeout: Duration) -> Option<TcpStream> {
    loop {
        let mut stream = accept_with_timeout(listener, timeout)?;
        let mut start = [0u8; 4];
        if !stream
            .peek(&mut start)
            .is_ok_and(|n| start[..n] == *b"GET ")
        {
            return Some(stream);
        }
        read_http_request(&mut stream);
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }
}

/// Read one whole HTTP request from `stream`: the header lines and then as many body bytes as
/// `Content-Length` says.
///
/// A stand-in server must do this before it answers. One that answers after a single read can
/// close the connection while the body is still on its way; the command then sees a reset
/// connection now and then (on macOS as "Invalid argument (os error 22)"), which makes a test fail
/// only on a busy machine. The stream's own read timeout bounds the wait.
pub fn read_http_request(stream: &mut TcpStream) -> String {
    let mut request = Vec::new();
    let mut buf = [0u8; 4096];
    let header_end = loop {
        if let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => return String::from_utf8_lossy(&request).into_owned(),
            Ok(n) => request.extend_from_slice(&buf[..n]),
        }
    };
    let body_len = String::from_utf8_lossy(&request[..header_end])
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    while request.len() < header_end + body_len {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => request.extend_from_slice(&buf[..n]),
        }
    }
    String::from_utf8_lossy(&request).into_owned()
}

/// Spawn `cmd` with piped stdout/stderr and wait up to `timeout`.
///
/// If the child does not exit within `timeout`, kills and reaps it and panics with
/// whatever stdout and stderr it printed so far.
pub fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> Output {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let begun = Instant::now();
    let child = loop {
        match cmd.spawn() {
            // A test that starts a program at this moment can hold a new copy of one open for a
            // blink, and Linux does not start a file that somebody writes.
            Err(e)
                if e.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && begun.elapsed() < timeout =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            child => break child.expect("spawn command"),
        }
    };
    wait_child_with_timeout(child, timeout)
}

/// Run `cmd` using [`DEFAULT_CMD_TIMEOUT`].
pub fn run_eva_cmd(cmd: &mut Command) -> Output {
    run_with_timeout(cmd, DEFAULT_CMD_TIMEOUT)
}

/// Wait for an already-spawned `child` up to `timeout`, draining any piped stdout/stderr
/// on background reader threads to prevent pipe-buffer deadlocks.
///
/// On timeout, kills and reaps the child and panics with captured stdout and stderr.
pub fn wait_child_with_timeout(mut child: Child, timeout: Duration) -> Output {
    let stdout_handle = child.stdout.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    break None;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("failed while waiting for child process: {err}");
            }
        }
    };

    if let Some(status) = status {
        let stdout = stdout_handle
            .map(|h| h.join().unwrap_or_default())
            .unwrap_or_default();
        let stderr = stderr_handle
            .map(|h| h.join().unwrap_or_default())
            .unwrap_or_default();
        Output {
            status,
            stdout,
            stderr,
        }
    } else {
        let _ = child.kill();
        let _ = child.wait();
        let stdout = stdout_handle
            .map(|h| h.join().unwrap_or_default())
            .unwrap_or_default();
        let stderr = stderr_handle
            .map(|h| h.join().unwrap_or_default())
            .unwrap_or_default();
        panic!(
            "child process timed out after {}s and was killed.\n--- stdout ---\n{}\n--- stderr ---\n{}",
            timeout.as_secs(),
            String::from_utf8_lossy(&stdout),
            String::from_utf8_lossy(&stderr),
        );
    }
}

/// Choose the clipboard stand-in program name for a target OS and Wayland state.
pub fn clipboard_program_name(os: &str, has_wayland: bool) -> &'static str {
    match os {
        "macos" => "pbcopy",
        "windows" => "clip",
        _ if has_wayland => "wl-copy",
        _ => "xclip",
    }
}

/// Stand-in clipboard executable installed for a test.
pub struct FakeClipboard {
    pub capture_path: PathBuf,
    pub tool_name: &'static str,
}

/// Install a stand-in clipboard executable in `bin_dir` for the current system
/// (respecting `WAYLAND_DISPLAY` on Linux) that captures its stdin into `capture_path`.
pub fn install_fake_clipboard(bin_dir: &Path, capture_path: &Path) -> FakeClipboard {
    let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    install_fake_clipboard_for(bin_dir, capture_path, std::env::consts::OS, has_wayland)
}

/// Install a stand-in clipboard executable in `bin_dir` for an explicit OS and Wayland state.
pub fn install_fake_clipboard_for(
    bin_dir: &Path,
    capture_path: &Path,
    os: &str,
    has_wayland: bool,
) -> FakeClipboard {
    fs::create_dir_all(bin_dir).expect("create fake clipboard bin dir");
    let tool_name = clipboard_program_name(os, has_wayland);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let script_path = bin_dir.join(tool_name);
        let script = format!(
            "#!/bin/sh\nIFS= read -r tok\nprintf '%s' \"$tok\" > '{}'\n",
            capture_path.display()
        );
        fs::write(&script_path, script).expect("write fake clipboard script");
        fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755))
            .expect("chmod fake clipboard script");
    }
    #[cfg(windows)]
    {
        let target_file = bin_dir.join(format!("{tool_name}.target"));
        fs::write(&target_file, capture_path.to_string_lossy().as_bytes())
            .expect("write fake clipboard target");
        write_rust_fake_exe(
            bin_dir,
            tool_name,
            "fake-clipboard",
            r#"
use std::io::Read;
fn main() {
    let exe = std::env::current_exe().unwrap();
    let target_file = exe.with_extension("target");
    let dest = std::fs::read_to_string(&target_file).unwrap();
    let mut buf = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut buf);
    std::fs::write(dest.trim(), &buf).unwrap();
}
"#,
        );
    }
    FakeClipboard {
        capture_path: capture_path.to_path_buf(),
        tool_name,
    }
}

/// Write a cross-platform fake executable into `dir`:
/// - On Unix: `dir/<name>` with a `#!/bin/sh` shebang (if not already present) and mode `0o755`.
/// - On Windows: `dir/<name>.cmd` with `@echo off\r\n` (if not already present) and CRLF line endings.
pub fn write_fake_executable(
    dir: &Path,
    name: &str,
    unix_body: &str,
    windows_body: &str,
) -> std::path::PathBuf {
    fs::create_dir_all(dir).expect("create fake executable bin dir");
    #[cfg(unix)]
    {
        let _ = windows_body;
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        let content = if unix_body.starts_with("#!") {
            unix_body.to_string()
        } else {
            format!("#!/bin/sh\n{unix_body}\n")
        };
        fs::write(&path, content).expect("write fake unix executable");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .expect("chmod fake unix executable");
        path
    }
    #[cfg(windows)]
    {
        let _ = unix_body;
        let path = dir.join(format!("{name}.cmd"));
        let normalized = windows_body.replace("\r\n", "\n").replace('\n', "\r\n");
        let content = if normalized.to_ascii_lowercase().starts_with("@echo off") {
            normalized
        } else {
            format!("@echo off\r\n{normalized}\r\n")
        };
        fs::write(&path, content).expect("write fake windows cmd");
        path
    }
}

/// Prepend `dir` to the current process `PATH` using the platform path separator.
pub fn prepend_path(dir: &Path) -> std::ffi::OsString {
    let mut paths = vec![dir.to_path_buf()];
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(paths).expect("join PATH entries")
}

/// Compile a small stand-in Windows `.exe` once per source via `rustc` and copy it into
/// `dir/<name>.exe`. Using a real `.exe` ensures `Command::new(name)` finds it first on `PATH`
/// on Windows (where `CreateProcessW` ignores `.cmd` wrappers) without depending on `System32`.
#[cfg(windows)]
pub fn write_rust_fake_exe(dir: &Path, name: &str, key: &str, rust_source: &str) -> PathBuf {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    // Cache the small binaries in this process only. Rust test statics never drop, so a
    // path cache left the source, executable and linker output behind at every test run.
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<u8>>>> = OnceLock::new();
    fs::create_dir_all(dir).expect("create fake exe dir");
    let dest = dir.join(format!("{name}.exe"));
    let mut map = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap();
    let bytes = map
        .entry(rust_source.to_owned())
        .or_insert_with(|| compile_fake_win_exe(key, rust_source));
    fs::write(&dest, bytes.as_slice()).expect("write fake exe into test bin dir");
    dest
}

#[cfg(windows)]
fn compile_fake_win_exe(key: &str, rust_source: &str) -> Vec<u8> {
    let scratch = tempfile::tempdir().expect("create temporary compiler directory");
    let src_path = scratch.path().join("stand_in.rs");
    let exe_path = scratch.path().join("stand_in.exe");
    fs::write(&src_path, rust_source).expect("write fake exe source");
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| std::ffi::OsString::from("rustc"));
    let out = Command::new(rustc)
        .args(["--edition=2021", "-o"])
        .arg(&exe_path)
        .arg(&src_path)
        .output()
        .expect("run rustc for test helper");
    assert!(
        out.status.success(),
        "rustc failed building fake exe `{key}`:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    fs::read(&exe_path).expect("read compiled fake exe")
}

/// A port for a program that a test starts, kept for this test until it is dropped.
///
/// The system gives a port that nobody holds to the next one who asks, so another test could get
/// the same number before the program listens. This one lies below the ports that the system gives
/// out by itself, and a UDP socket with the same number tells every other test that it is taken.
pub struct KeptPort {
    pub number: u16,
    _kept: UdpSocket,
}

pub fn keep_a_port() -> KeptPort {
    const FIRST: u32 = 25_000;
    const COUNT: u32 = 5_000;
    let start = std::process::id() % COUNT;
    for step in 0..COUNT {
        let number = u16::try_from(FIRST + (start + step) % COUNT).unwrap();
        let Ok(kept) = UdpSocket::bind(("127.0.0.1", number)) else {
            continue;
        };
        if TcpListener::bind(("127.0.0.1", number)).is_ok() {
            return KeptPort {
                number,
                _kept: kept,
            };
        }
    }
    panic!("every port from {FIRST} on is taken");
}

/// The folders of the system's own programs. The programs of the person who runs the tests, in
/// which they may be signed in, are in none of them.
#[allow(dead_code)]
pub fn system_path() -> std::ffi::OsString {
    #[cfg(unix)]
    {
        "/usr/bin:/bin:/usr/sbin:/sbin".into()
    }
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        std::env::join_paths([root.join("System32"), root]).unwrap_or_default()
    }
}

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::settings::SettingsCheck;
use crate::{AgentEntry, FolderTotal, Os, ProcessIdentity, VaultInfo};

/// Default timeout for loopback HTTP probes.
pub const LOCAL_TIMEOUT: Duration = Duration::from_secs(2);

/// Outcome of running a subprocess with stdout discarded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandOutcome {
    Exited { code: i32, stderr: String },
    TimedOut,
    NotFound,
}

/// Default agent CLI names inspected when using the local environment.
pub const DEFAULT_AGENTS: &[(&str, &str)] = &[
    ("OMP", "omp"),
    ("Pi", "pi"),
    ("Claude Code", "claude"),
    ("Codex", "codex"),
    ("Hermes", "hermes"),
    ("opencode", "opencode"),
    ("Antigravity", "agy"),
];

/// Abstraction over all host interactions so checks stay pure and testable.
pub trait HostEnv {
    /// Operating system family.
    fn os(&self) -> Os;

    /// CPU architecture name (e.g. `"arm64"`, `"x86_64"`).
    fn arch(&self) -> &str;

    /// Run a command with stdin closed and combined stdout+stderr output.
    ///
    /// Returns `(None, String::new())` when the command could not start or timed out.
    fn run(&self, argv: &[&str], timeout: Duration) -> (Option<i32>, String);

    /// Run a command with stdin closed and stdout discarded, capturing only stderr.
    fn run_discard_stdout(&self, argv: &[&str], timeout: Duration) -> CommandOutcome {
        match self.run(argv, timeout) {
            (Some(code), text) => CommandOutcome::Exited { code, stderr: text },
            (None, _) => CommandOutcome::TimedOut,
        }
    }

    /// Locate an executable by name on `PATH`.
    fn which(&self, name: &str) -> Option<String>;

    /// Read a UTF-8 text file, trimming surrounding whitespace.
    fn read_file(&self, path: &Path) -> Option<String>;

    /// Read a UTF-8 text file without trimming surrounding whitespace.
    fn read_raw_file(&self, path: &Path) -> Option<String> {
        self.read_file(path)
    }
    /// Whether `path` exists and is a regular file.
    fn is_file(&self, path: &Path) -> bool;

    /// Whether something is accepting TCP connections on `127.0.0.1:<port>`.
    fn listening(&self, port: u16) -> bool;

    /// Fetch up to 4096 bytes of a loopback HTTP response body, ignoring proxies and redirects.
    fn local_text(&self, port: u16, path: &str) -> String;

    /// Read an environment variable.
    fn env_var(&self, name: &str) -> Option<String>;

    /// Current user's home directory, if known.
    fn home_dir(&self) -> Option<PathBuf>;

    /// Data directory to check (from `EVA_HOME` or a neutral default).
    fn data_dir(&self) -> PathBuf;

    /// Ensure `dir` exists (mode `0o700` on Unix) and can be written to, leaving no leftover file.
    fn ensure_writable(&self, dir: &Path) -> bool;

    /// Whether `dir` is this account's own and open to it, and a write is refused all the same: the
    /// program that started Eva keeps her in a closed room (sandbox).
    fn is_kept_out(&self, dir: &Path) -> bool {
        let _ = dir;
        false
    }

    /// Unix permission bits for `dir`, or `None` on non-Unix platforms or errors.
    fn dir_mode(&self, dir: &Path) -> Option<u32>;

    /// Unix permission bits for a regular file `path`, or `None` if missing, not a regular file,
    /// or on non-Unix platforms. Never opens or reads the file contents.
    fn file_mode(&self, path: &Path) -> Option<u32> {
        let _ = path;
        None
    }

    /// Whether `path` itself is a link to another place.
    fn is_link(&self, path: &Path) -> bool {
        let _ = path;
        false
    }

    /// Ask the daemon's own settings reader whether it can start with the file at `path`.
    fn settings_check(&self, path: &Path) -> SettingsCheck {
        let _ = path;
        SettingsCheck::NotAsked
    }

    /// Free bytes on the filesystem holding `dir`.
    fn free_bytes(&self, dir: &Path) -> Option<u64>;

    /// Count the folders inside `dir` and the space they use. Links are never followed.
    fn folder_total(&self, dir: &Path) -> FolderTotal {
        let _ = dir;
        FolderTotal { complete: true, ..FolderTotal::default() }
    }

    /// Classify the OS credential vault without opening or reading any secret.
    fn probe_vault(&self) -> VaultInfo {
        default_probe_vault(self)
    }

    /// Check whether a named key exists in the OS credential vault without returning its value.
    ///
    /// Returns `None` when vault probing is unavailable.
    fn vault_has_secret(&self, key: &str) -> Option<bool> {
        let _ = key;
        None
    }

    /// Whether Eva's local model server itself owns `port`.
    fn model_port_owned(&self, _port: u16) -> bool {
        false
    }

    /// Inspect a live process by PID so stale server records can be detected safely.
    fn process_identity(&self, _pid: u32) -> Option<ProcessIdentity> {
        None
    }

    /// A failed probe is different from a process that is no longer there.
    fn try_process_identity(&self, pid: u32) -> Result<Option<ProcessIdentity>, &'static str> {
        Ok(self.process_identity(pid))
    }

    /// Whether Docker is available inside the WSL distribution on Windows.
    fn wsl_docker(&self) -> bool {
        false
    }

    /// Inventory of known agent CLIs.
    fn agent_inventory(&self) -> Vec<AgentEntry> {
        default_agent_inventory(self)
    }
}

/// Real host environment backed by the Rust standard library.
#[derive(Debug, Default, Clone)]
pub struct RealEnv {
    data_dir: Option<PathBuf>,
    settings_reader: Option<fn(&Path) -> SettingsCheck>,
}

impl RealEnv {
    pub fn new() -> Self {
        Self::default()
    }

    /// Check the Eva that lives in `data_dir`, whatever the environment says.
    pub fn at(mut self, data_dir: PathBuf) -> Self {
        self.data_dir = Some(data_dir);
        self
    }

    /// Ask `reader` whether the daemon can start with a settings file.
    pub fn with_settings_reader(mut self, reader: fn(&Path) -> SettingsCheck) -> Self {
        self.settings_reader = Some(reader);
        self
    }
}

impl HostEnv for RealEnv {
    fn os(&self) -> Os {
        #[cfg(target_os = "macos")]
        {
            Os::Darwin
        }
        #[cfg(target_os = "windows")]
        {
            Os::Windows
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            Os::Linux
        }
    }

    fn arch(&self) -> &str {
        #[cfg(target_arch = "aarch64")]
        {
            "arm64"
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            env::consts::ARCH
        }
    }

    fn run(&self, argv: &[&str], timeout: Duration) -> (Option<i32>, String) {
        run_command(argv, timeout)
    }

    fn run_discard_stdout(&self, argv: &[&str], timeout: Duration) -> CommandOutcome {
        run_command_discard_stdout(argv, timeout)
    }

    fn which(&self, name: &str) -> Option<String> {
        which_in_path(name)
    }

    fn read_file(&self, path: &Path) -> Option<String> {
        read_bounded_bytes(path).map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string())
    }

    fn read_raw_file(&self, path: &Path) -> Option<String> {
        read_bounded_bytes(path).and_then(|bytes| String::from_utf8(bytes).ok())
    }

    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn listening(&self, port: u16) -> bool {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok()
    }

    fn local_text(&self, port: u16, path: &str) -> String {
        local_text_with_timeout(port, path, LOCAL_TIMEOUT)
    }

    fn env_var(&self, name: &str) -> Option<String> {
        env::var(name).ok()
    }

    fn home_dir(&self) -> Option<PathBuf> {
        #[cfg(windows)]
        {
            env::var_os("USERPROFILE")
                .filter(|v| !v.is_empty())
                .or_else(|| env::var_os("HOME").filter(|v| !v.is_empty()))
                .map(PathBuf::from)
        }
        #[cfg(not(windows))]
        {
            env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .or_else(|| env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
                .map(PathBuf::from)
        }
    }

    fn data_dir(&self) -> PathBuf {
        if let Some(dir) = &self.data_dir {
            return dir.clone();
        }
        if let Some(raw) = env::var_os("EVA_HOME").filter(|v| !v.is_empty()) {
            let p = PathBuf::from(raw);
            return strip_verbatim_path(p.canonicalize().unwrap_or(p));
        }
        if let Some(raw) = env::var_os("WORKBENCH_DATA").filter(|v| !v.is_empty()) {
            let p = PathBuf::from(raw);
            return strip_verbatim_path(p.canonicalize().unwrap_or(p));
        }
        let base = self
            .home_dir()
            .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        base.join(".eva-runtime")
    }

    fn ensure_writable(&self, dir: &Path) -> bool {
        can_write_in(dir)
    }

    fn is_kept_out(&self, dir: &Path) -> bool {
        self.home_dir().is_some_and(|home| is_open_to_the_owner(dir, &home)) && !can_write_in(dir)
    }

    fn dir_mode(&self, dir: &Path) -> Option<u32> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(dir).ok().map(|m| m.permissions().mode())
        }
        #[cfg(not(unix))]
        {
            let _ = dir;
            None
        }
    }

    fn file_mode(&self, path: &Path) -> Option<u32> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(path)
                .ok()
                .filter(|m| m.is_file())
                .map(|m| m.permissions().mode())
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            None
        }
    }

    fn is_link(&self, path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
    }

    fn settings_check(&self, path: &Path) -> SettingsCheck {
        self.settings_reader.map_or(SettingsCheck::NotAsked, |reader| reader(path))
    }

    fn free_bytes(&self, dir: &Path) -> Option<u64> {
        free_disk_bytes(dir)
    }

    fn folder_total(&self, dir: &Path) -> FolderTotal {
        measure_folders(dir, FOLDER_TIMEOUT)
    }

    fn process_identity(&self, pid: u32) -> Option<ProcessIdentity> {
        real_process_identity(pid)
    }

    #[cfg(windows)]
    fn try_process_identity(&self, pid: u32) -> Result<Option<ProcessIdentity>, &'static str> {
        checked_windows_process(pid)
    }
}

fn read_bounded_bytes(path: &Path) -> Option<Vec<u8>> {
    const MAX_DOCTOR_READ_BYTES: u64 = 1024 * 1024;
    let is_ok = |meta: &fs::Metadata| meta.is_file() && meta.len() <= MAX_DOCTOR_READ_BYTES;
    if !is_ok(&fs::metadata(path).ok()?) {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let fmeta = file.metadata().ok()?;
    if !is_ok(&fmeta) {
        return None;
    }
    let mut bytes = Vec::with_capacity(fmeta.len() as usize);
    file.take(MAX_DOCTOR_READ_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    ((bytes.len() as u64) <= MAX_DOCTOR_READ_BYTES).then_some(bytes)
}

/// Longest time spent adding up folder sizes in one check.
const FOLDER_TIMEOUT: Duration = Duration::from_secs(4);

fn measure_folders(dir: &Path, limit: Duration) -> FolderTotal {
    let started = Instant::now();
    let entries = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten();
    let is_dir = |path: &Path| path.symlink_metadata().is_ok_and(|m| m.is_dir());
    let mut open: Vec<PathBuf> = entries(dir).map(|e| e.path()).filter(|p| is_dir(p)).collect();
    let mut total = FolderTotal { folders: open.len(), bytes: 0, complete: true };
    while let Some(folder) = open.pop() {
        if started.elapsed() > limit {
            total.complete = false;
            break;
        }
        for entry in entries(&folder) {
            match entry.path().symlink_metadata() {
                Ok(m) if m.is_dir() => open.push(entry.path()),
                Ok(m) => total.bytes += m.len(),
                Err(_) => {}
            }
        }
    }
    total
}

/// Strips the Windows extended-length verbatim path prefix (`\\?\` or `\\?\UNC\`).
pub fn strip_verbatim_prefix(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        if let Some(unc) = rest
            .strip_prefix(r"UNC\")
            .or_else(|| rest.strip_prefix(r"unc\"))
        {
            format!(r"\\{unc}")
        } else {
            rest.to_string()
        }
    } else {
        path.to_string()
    }
}

/// Strips the Windows extended-length verbatim path prefix from a `PathBuf`.
pub fn strip_verbatim_path(path: PathBuf) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw.starts_with(r"\\?\") {
        PathBuf::from(strip_verbatim_prefix(&raw))
    } else {
        path
    }
}

/// First non-empty trimmed line of `text`, or `""`.
pub fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
}

/// Quote a path as one shell word for a command the user copies into a terminal.
pub fn quote_path(path: &str, os: Os) -> String {
    if os == Os::Windows {
        let escaped = path.replace('"', r#"\""#);
        return format!("\"{escaped}\"");
    }
    let has_shell_meta = path
        .chars()
        .any(|c| matches!(c, '"' | '$' | '`' | '\\' | '!'));
    if !has_shell_meta {
        return format!("\"{path}\"");
    }
    posix_single_quote(path)
}

fn posix_single_quote(text: &str) -> String {
    if text.is_empty() {
        return "''".to_string();
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for ch in text.chars() {
        if ch == '\'' {
            out.push_str("'\"'\"'");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

enum Chunk {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    ReadError,
}

fn read_pipe(
    mut pipe: impl Read + Send + 'static,
    stream: fn(Vec<u8>) -> Chunk,
    tx: std::sync::mpsc::SyncSender<Chunk>,
) {
    thread::spawn(move || loop {
        let mut buf = vec![0; 8192];
        let count = match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                let _ = tx.send(Chunk::ReadError);
                break;
            }
        };
        buf.truncate(count);
        if tx.send(stream(buf)).is_err() {
            break;
        }
    });
}

// A helper can inherit an output pipe and outlive the command. Wait for both the
// direct child and EOF against one deadline. Keep the output here, so a reader
// blocked until the next write or EOF cannot retain it after a timeout.
fn collect_output(mut child: Child, timeout: Duration, stderr_limit: u64) -> Option<Output> {
    use std::sync::mpsc::{sync_channel, RecvTimeoutError};

    // These are short version and status probes. Reject oversized responses
    // instead of treating a partial JSON document or version as trustworthy.
    const MAX_OUTPUT: usize = 1024 * 1024;
    let deadline = Instant::now() + timeout;
    let (tx, rx) = sync_channel(2);
    if let Some(pipe) = child.stdout.take() {
        read_pipe(pipe, Chunk::Stdout, tx.clone());
    }
    if let Some(pipe) = child.stderr.take() {
        read_pipe(pipe.take(stderr_limit), Chunk::Stderr, tx.clone());
    }
    drop(tx);

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut status = None;
    let mut eof = false;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        if status.is_none() {
            match child.try_wait() {
                Ok(result) => status = result,
                Err(_) => break,
            }
        }
        let wait = left.min(Duration::from_millis(10));
        if eof {
            if let Some(status) = status {
                return Some(Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            thread::sleep(wait);
            continue;
        }
        match rx.recv_timeout(wait) {
            Ok(Chunk::Stdout(bytes)) if stdout.len() + stderr.len() + bytes.len() <= MAX_OUTPUT => {
                stdout.extend(bytes)
            }
            Ok(Chunk::Stderr(bytes)) if stdout.len() + stderr.len() + bytes.len() <= MAX_OUTPUT => {
                stderr.extend(bytes)
            }
            Ok(_) => break,
            Err(RecvTimeoutError::Disconnected) => eof = true,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    None
}

/// Run a diagnostic with stdin closed. Exceeding the deadline or 1 MiB of
/// combined output discards the result.
pub fn run_command(argv: &[&str], timeout: Duration) -> (Option<i32>, String) {
    let Some((program, args)) = argv.split_first() else {
        return (None, String::new());
    };
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let Ok(child) = cmd.spawn() else {
        return (None, String::new());
    };
    let Some(output) = collect_output(child, timeout, u64::MAX) else {
        return (None, String::new());
    };
    let mut combined = output.stdout;
    let err_bytes = output.stderr;
    if !err_bytes.is_empty() {
        if !combined.is_empty() && !combined.ends_with(b"\n") {
            combined.push(b'\n');
        }
        combined.extend_from_slice(&err_bytes);
    }

    let cleaned = String::from_utf8_lossy(&combined)
        .replace('\0', "")
        .trim()
        .to_string();
    (output.status.code(), cleaned)
}

/// Run a subprocess with stdin closed, stdout discarded (`Stdio::null()`), stderr captured,
/// and a hard deadline. Never reads or retains stdout.
pub fn run_command_discard_stdout(argv: &[&str], timeout: Duration) -> CommandOutcome {
    const MAX_STDERR_BYTES: u64 = 64 * 1024;

    let Some((program, args)) = argv.split_first() else {
        return CommandOutcome::NotFound;
    };
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // The log that gcloud keeps of each call can hold the token that nobody wants here.
    cmd.env("CLOUDSDK_CORE_DISABLE_FILE_LOGGING", "1");
    // Bare gcloud ADC probes must not silently succeed via an ambient service account override.
    cmd.env_remove("GOOGLE_APPLICATION_CREDENTIALS");

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return CommandOutcome::NotFound;
        }
        Err(err) => {
            return CommandOutcome::Exited {
                code: -1,
                stderr: err.to_string(),
            };
        }
    };

    let Some(output) = collect_output(child, timeout, MAX_STDERR_BYTES) else {
        return CommandOutcome::TimedOut;
    };
    let err_bytes = output.stderr;
    let stderr = String::from_utf8_lossy(&err_bytes)
        .replace('\0', "")
        .trim()
        .to_string();
    CommandOutcome::Exited {
        code: output.status.code().unwrap_or(-1),
        stderr,
    }
}

fn which_in_path(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    let dirs: Vec<PathBuf> = env::var_os("PATH")
        .map(|v| env::split_paths(&v).collect())
        .unwrap_or_default();

    #[cfg(windows)]
    {
        let exts: Vec<String> = env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
            .split(';')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .collect();
        find_executable_in_dirs(name, &dirs, &exts)
    }
    #[cfg(not(windows))]
    {
        find_executable_in_dirs(name, &dirs, &[])
    }
}

fn find_executable_in_dirs(name: &str, dirs: &[PathBuf], pathext: &[String]) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    let has_ext = Path::new(name).extension().is_some();
    for dir in dirs {
        if !has_ext && !pathext.is_empty() {
            for ext in pathext {
                let candidate = dir.join(format!("{name}{ext}"));
                if is_executable(&candidate) {
                    return Some(candidate.to_string_lossy().into_owned());
                }
            }
        }
        let direct = dir.join(name);
        if is_executable(&direct) {
            return Some(direct.to_string_lossy().into_owned());
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Whether files can be made in `dir`, tried with one that is deleted again. A folder that is not
/// there yet is made and taken away again: only a data folder that nobody made counts as a new Eva.
pub fn can_write_in(dir: &Path) -> bool {
    let missing: Vec<&Path> = dir.ancestors().take_while(|folder| !folder.as_os_str().is_empty() && !folder.exists()).collect();
    let can = fs::create_dir_all(dir).is_ok() && takes_a_file(dir);
    for folder in missing {
        let _ = fs::remove_dir(folder);
    }
    can
}

/// Whether the rights of `dir`, or of the folder it would be made in, let whoever owns `home` write.
fn is_open_to_the_owner(dir: &Path, home: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let there = dir.ancestors().find(|folder| folder.exists()).and_then(|folder| fs::metadata(folder).ok());
        let (Some(there), Ok(home)) = (there, fs::metadata(home)) else { return false };
        there.is_dir() && there.uid() == home.uid() && there.mode() & 0o300 == 0o300
    }
    #[cfg(not(unix))]
    {
        let _ = (dir, home);
        false
    }
}

fn takes_a_file(dir: &Path) -> bool {

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    for _ in 0..8 {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let probe = dir.join(format!(".eva-doctor-probe-{pid}-{seq}"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe)
        {
            Ok(file) => {
                drop(file);
                let _ = fs::remove_file(&probe);
                return true;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    }
    false
}

fn free_disk_bytes(dir: &Path) -> Option<u64> {
    let dir = dir.ancestors().find(|folder| folder.exists())?;
    #[cfg(unix)]
    {
        let target = dir.to_string_lossy();
        let (code, text) = run_command(&["df", "-Pk", target.as_ref()], Duration::from_secs(3));
        if code != Some(0) {
            return None;
        }
        let line = text.lines().nth(1)?;
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            return None;
        }
        let avail_kib: u64 = cols[3].parse().ok()?;
        avail_kib.checked_mul(1024)
    }
    #[cfg(windows)]
    {
        let abs = strip_verbatim_path(dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()));
        let text = abs.to_string_lossy();
        let drive = text.chars().next()?;
        if !drive.is_ascii_alphabetic() {
            return None;
        }
        let script = format!("(Get-PSDrive -Name '{drive}').Free");
        let (code, out) = run_command(
            &["powershell", "-NoProfile", "-Command", &script],
            Duration::from_secs(5),
        );
        if code != Some(0) {
            return None;
        }
        first_line(&out).parse::<u64>().ok()
    }
}

/// Fetch up to 4096 bytes of an HTTP 2xx body from `127.0.0.1:<port><path>`.
///
/// Never uses proxies, never follows redirects, and stops within `timeout`.
pub fn local_text_with_timeout(port: u16, path: &str, timeout: Duration) -> String {
    const MAX_BODY: usize = 4096;
    const MAX_HEADER: usize = 16 * 1024;

    let deadline = Instant::now() + timeout;
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = match TcpStream::connect_timeout(&addr, timeout) {
        Ok(s) => s,
        Err(_) => return String::new(),
    };
    let _ = stream.set_write_timeout(Some(timeout));

    let req_path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let req = format!(
        "GET {req_path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return String::new();
    }

    let mut raw = Vec::new();
    let mut buf = [0u8; 1024];
    let mut header_end: Option<usize> = None;

    while header_end.is_none() {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            return String::new();
        };
        if rem.is_zero() {
            return String::new();
        }
        let _ = stream.set_read_timeout(Some(rem));
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if let Some(pos) = find_header_end(&raw) {
                    header_end = Some(pos);
                    break;
                }
                if raw.len() >= MAX_HEADER {
                    return String::new();
                }
            }
            Err(_) => return String::new(),
        }
    }

    let Some(hdr_end) = header_end else {
        return String::new();
    };
    let head_str = String::from_utf8_lossy(&raw[..hdr_end]);
    let mut lines = head_str.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let Some(status_code) = parse_http_status(status_line) else {
        return String::new();
    };
    // Refuse redirects and non-2xx responses.
    if !(200..300).contains(&status_code) {
        return String::new();
    }

    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            } else if key.eq_ignore_ascii_case("content-length") {
                if let Ok(len) = val.parse::<usize>() {
                    content_length = Some(len);
                }
            }
        }
    }

    let mut body_raw = raw[hdr_end + 4..].to_vec();
    let target_len = if chunked {
        MAX_BODY + 512
    } else {
        content_length.map_or(MAX_BODY, |cl| cl.min(MAX_BODY))
    };

    while body_raw.len() < target_len {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if rem.is_zero() {
            break;
        }
        let _ = stream.set_read_timeout(Some(rem));
        let want = (target_len - body_raw.len()).min(buf.len());
        match stream.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => body_raw.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }

    let body = if chunked {
        match decode_chunked(&body_raw, MAX_BODY) {
            Some(decoded) => decoded,
            None => return String::new(),
        }
    } else {
        body_raw.truncate(MAX_BODY);
        body_raw
    };

    String::from_utf8_lossy(&body).into_owned()
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_http_status(line: &str) -> Option<u16> {
    let mut parts = line.split_whitespace();
    let version = parts.next()?;
    if !version.starts_with("HTTP/1.") {
        return None;
    }
    let code_str = parts.next()?;
    if code_str.len() != 3 {
        return None;
    }
    code_str.parse::<u16>().ok()
}

fn decode_chunked(input: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < input.len() && out.len() < limit {
        let rel_end = input[pos..].windows(2).position(|w| w == b"\r\n")?;
        let size_line = std::str::from_utf8(&input[pos..pos + rel_end]).ok()?;
        let size_hex = size_line.split(';').next()?.trim();
        let size = usize::from_str_radix(size_hex, 16).ok()?;
        pos += rel_end + 2;
        if size == 0 {
            return Some(out);
        }
        let avail = input.len().saturating_sub(pos);
        let take = size.min(avail).min(limit - out.len());
        out.extend_from_slice(&input[pos..pos + take]);
        if avail < size {
            return Some(out);
        }
        pos += size;
        if input.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        }
    }
    Some(out)
}

fn default_probe_vault<E: HostEnv + ?Sized>(env: &E) -> VaultInfo {
    match env.os() {
        Os::Darwin => {
            if env.is_file(Path::new("/usr/bin/security")) {
                VaultInfo {
                    kind: "macos.Keychain".to_string(),
                    name: "macOS Keychain".to_string(),
                }
            } else {
                VaultInfo {
                    kind: "vault.fail.Keychain".to_string(),
                    name: "macOS Keychain".to_string(),
                }
            }
        }
        Os::Windows => VaultInfo {
            kind: "windows.CredentialManager".to_string(),
            name: "Windows Credential Manager".to_string(),
        },
        Os::Linux => {
            let has_dbus = env
                .env_var("DBUS_SESSION_BUS_ADDRESS")
                .is_some_and(|v| !v.is_empty());
            if has_dbus
                && (env.which("secret-tool").is_some()
                    || env.which("gnome-keyring-daemon").is_some()
                    || env.which("kwalletd6").is_some()
                    || env.which("kwalletd5").is_some())
            {
                VaultInfo {
                    kind: "linux.SecretService".to_string(),
                    name: "Secret Service".to_string(),
                }
            } else {
                VaultInfo {
                    kind: "vault.fail.SecretService".to_string(),
                    name: "Secret Service".to_string(),
                }
            }
        }
    }
}

/// Resolve the same agent in Doctor, Models, Chat and Work.
/// The caller supplies the launch environment. Never inspect a project folder
/// through a relative or empty PATH entry, or silently replace a pinned choice.
pub struct AgentSearch<'a> {
    pub windows: bool,
    pub requested: Option<&'a str>,
    pub path: Option<&'a OsStr>,
    pub home: Option<&'a Path>,
}

impl AgentSearch<'_> {
    /// npm can put extensionless Unix launcher scripts ahead of native
    /// programs on Windows. The same choice must reach each launch path.
    pub fn handles(name: &str, windows: bool) -> bool {
        matches!(name, "omp" | "pi") || windows && matches!(name, "codex" | "claude")
    }

    /// Resolve an executable by metadata only, without invoking it.
    pub fn resolve(&self, name: &str) -> Option<PathBuf> {
        self.find(name, &RealEnv::new())
    }

    fn find<E: HostEnv + ?Sized>(&self, name: &str, host: &E) -> Option<PathBuf> {
        if !Self::handles(name, self.windows) {
            return None;
        }
        let runnable = |p: &Path| {
            if cfg!(unix) && !self.windows {
                host.file_mode(p).is_some_and(|mode| mode & 0o111 != 0)
            } else {
                host.is_file(p)
            }
        };
        if let Some(value) = self.requested.map(str::trim).filter(|s| !s.is_empty()) {
            let path = PathBuf::from(value);
            return (path.is_absolute() && runnable(&path)).then_some(path);
        }
        let mut dirs: Vec<_> = self.path.into_iter().flat_map(env::split_paths)
            .filter(|p| p.is_absolute()).collect();
        if let Some(home) = self.home.filter(|p| p.is_absolute()) {
            dirs.extend([".local/bin", ".cargo/bin", ".pi/agent/bin", ".bun/bin"]
                .map(|dir| home.join(dir)));
        }
        // Prefer a standalone program to a Windows npm script, including
        // when only the script is on PATH. Shared models check .exe again.
        let extensions: &[&str] = if self.windows { &[".exe", ".cmd", ".bat"] } else { &[""] };
        for ext in extensions {
            let file = format!("{name}{ext}");
            if let Some(path) = dirs.iter().map(|dir| dir.join(&file)).find(|p| runnable(p)) {
                return Some(path);
            }
        }
        None
    }
}

fn default_agent_inventory<E: HostEnv + ?Sized>(env: &E) -> Vec<AgentEntry> {
    DEFAULT_AGENTS
        .iter()
        .map(|&(name, bin)| {
            let shell = env.which(bin);
            let found = if AgentSearch::handles(bin, env.os() == Os::Windows) {
                AgentSearch {
                    windows: env.os() == Os::Windows,
                    requested: env.env_var(&format!("WB_{}_BIN", bin.to_ascii_uppercase())).as_deref(),
                    path: env.env_var("PATH").as_deref().map(OsStr::new),
                    home: env.home_dir().as_deref(),
                }.find(bin, env).map(|p| p.to_string_lossy().into_owned())
            } else {
                shell.clone()
            };
            if let Some(path) = found {
                // Preserve existing PATH probes. Do not start newly detected
                // home-folder programs as a side effect of a health check.
                let on_path = shell.as_deref() == Some(path.as_str());
                let (version, error) = if on_path {
                    let (code, text) = env.run(&[&path, "--version"], Duration::from_secs(5));
                    let line = first_line(&text).to_string();
                    if code == Some(0) {
                        (line, String::new())
                    } else {
                        let problem = if line.is_empty() {
                            match code {
                                Some(c) => format!("exited with status {c}"),
                                None => "did not answer in time".to_string(),
                            }
                        } else {
                            line
                        };
                        (String::new(), problem)
                    }
                } else {
                    (String::new(), String::new())
                };
                AgentEntry {
                    name: name.to_string(),
                    installed: true,
                    path,
                    on_path,
                    version,
                    hint: if on_path { String::new() } else { "Eva can use this file without changing PATH.".into() },
                    error,
                }
            } else {
                AgentEntry {
                    name: name.to_string(),
                    installed: false,
                    path: String::new(),
                    on_path: false,
                    version: String::new(),
                    hint: String::new(),
                    error: String::new(),
                }
            }
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn parse_linux_proc_stat(stat: &str) -> Option<(char, String)> {
    let rparen = stat.rfind(')')?;
    let rest = stat.get(rparen + 1..)?.trim_start();
    let mut fields = rest.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let starttime = fields.nth(18)?;
    if starttime.is_empty() || !starttime.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((state, starttime.to_string()))
}

fn real_process_identity(pid: u32) -> Option<ProcessIdentity> {
    #[cfg(target_os = "linux")]
    {
        let proc_dir = PathBuf::from(format!("/proc/{pid}"));
        let stat = fs::read_to_string(proc_dir.join("stat")).ok()?;
        let (state, start_id) = parse_linux_proc_stat(&stat)?;
        if matches!(state, 'Z' | 'X' | 'x') {
            return None;
        }
        let program = fs::read_link(proc_dir.join("exe"))
            .ok()
            .map(|p| {
                let s = p.to_string_lossy().into_owned();
                s.strip_suffix(" (deleted)").unwrap_or(&s).to_string()
            })
            .or_else(|| {
                let raw = fs::read(proc_dir.join("cmdline")).ok()?;
                let first = raw.split(|&b| b == 0).next()?;
                if first.is_empty() {
                    None
                } else {
                    Some(String::from_utf8_lossy(first).into_owned())
                }
            })
            .unwrap_or_default();
        Some(ProcessIdentity {
            pid,
            start_id,
            program,
        })
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let pid_str = pid.to_string();
        let (code, stdout) = run_command(
            &["ps", "-o", "state=,lstart=,comm=", "-p", &pid_str],
            Duration::from_secs(2),
        );
        if code != Some(0) {
            return None;
        }
        let line = stdout.lines().find(|l| !l.trim().is_empty())?.trim();
        let mut tokens = line.split_whitespace();
        let state = tokens.next()?;
        if state.starts_with('Z') || state.starts_with('X') {
            return None;
        }
        let mut lstart_parts = Vec::with_capacity(5);
        for _ in 0..5 {
            lstart_parts.push(tokens.next()?);
        }
        let start_id = lstart_parts.join(" ");
        let program = tokens.collect::<Vec<_>>().join(" ");
        Some(ProcessIdentity {
            pid,
            start_id,
            program,
        })
    }
    #[cfg(windows)]
    {
        checked_windows_process(pid).ok().flatten()
    }
}

#[cfg(any(windows, test))]
fn windows_start_id(ticks: u64) -> Option<String> {
    // Serve records use the microsecond precision of Win32_Process.CreationDate.
    // FILETIME counts 100 ns units. Preserve the integer precision of old records.
    let birth = ticks - ticks % 10;
    (birth != 0).then(|| birth.to_string())
}

#[cfg(windows)]
fn checked_windows_process(pid: u32) -> Result<Option<ProcessIdentity>, &'static str> {
    use winsafe::{co, prelude::*, HPROCESS};

    const UNKNOWN: &str = "Eva could not check the model server process. Its record was left alone.";
    if pid == 0 {
        return Err(UNKNOWN);
    }
    // Read the path and birth from one handle. It cannot change owners if a
    // process exits and Windows reuses its PID during the check.
    let access = co::PROCESS::QUERY_LIMITED_INFORMATION | co::PROCESS::SYNCHRONIZE;
    let process = match HPROCESS::OpenProcess(access, false, pid) {
        Ok(handle) => handle,
        // A missing PID can give this error. Confirm absence independently
        // before offering to move the record. Access denied is inconclusive.
        Err(err) if err == co::ERROR::INVALID_PARAMETER => return windows_process_identity(pid, run_command),
        Err(_) => return Err(UNKNOWN),
    };
    let mut created = winsafe::FILETIME::default();
    process
        .GetProcessTimes(&mut created, &mut Default::default(), &mut Default::default(), &mut Default::default())
        .map_err(|_| UNKNOWN)?;
    let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    let start_id = windows_start_id(ticks).ok_or(UNKNOWN)?;
    let program = process.QueryFullProcessImageName(co::PROCESS_NAME::WIN32).map_err(|_| UNKNOWN)?;
    if program.is_empty() || process.WaitForSingleObject(Some(0)) != Ok(co::WAIT::TIMEOUT) {
        return Err(UNKNOWN);
    }
    Ok(Some(ProcessIdentity { pid, start_id, program }))
}

#[cfg(any(windows, test))]
fn windows_process_identity(
    pid: u32,
    mut run: impl FnMut(&[&str], Duration) -> (Option<i32>, String),
) -> Result<Option<ProcessIdentity>, &'static str> {
    const UNKNOWN: &str = "Eva could not check the model server process. Its record was left alone.";
    let script = format!(
        "$ErrorActionPreference = 'Stop'; $p = Get-CimInstance Win32_Process -Filter 'ProcessId={pid}'; \
         if ($null -eq $p) {{ 'absent' }} else {{ \"$($p.CreationDate.ToFileTimeUtc())|$($p.ExecutablePath)\" }}"
    );
    let args = ["powershell", "-NoProfile", "-NonInteractive", "-Command", &script];
    // Loading CIM for the first time can take longer than one probe. A missing
    // process gives a definite answer and needs no retry.
    let mut probe = || run(&args, Duration::from_secs(3));
    let (mut code, mut text) = probe();
    if code.is_none() {
        (code, text) = probe();
    }
    if code != Some(0) {
        return Err(UNKNOWN);
    }
    if text == "absent" {
        return Ok(None);
    }
    let (start, program) = text.split_once('|').ok_or(UNKNOWN)?;
    if start.parse::<u64>().unwrap_or(0) == 0 || program.trim().is_empty() || program.contains(['|', '\r', '\n']) {
        return Err(UNKNOWN);
    }
    Ok(Some(ProcessIdentity { pid, start_id: start.into(), program: program.into() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_birth_matches_the_precision_of_saved_server_records() {
        let start = 133_000_000_000_000_120;
        for tail in 0..10 {
            assert_eq!(windows_start_id(start + tail), Some(start.to_string()));
        }
        assert_ne!(windows_start_id(start), windows_start_id(start + 10));
        assert_eq!(windows_start_id(0), None);
    }

    #[test]
    fn a_slow_first_windows_process_probe_is_retried_once() {
        let mut calls = 0;
        let found = windows_process_identity(42, |args, timeout| {
            assert!(args[4].contains("ProcessId=42"));
            assert_eq!(timeout, Duration::from_secs(3));
            calls += 1;
            if calls == 1 { (None, String::new()) } else { (Some(0), r"123450|C:\demo folder\server.exe".into()) }
        });
        assert_eq!(found, Ok(Some(ProcessIdentity {
            pid: 42, start_id: "123450".into(), program: r"C:\demo folder\server.exe".into(),
        })));
        assert_eq!(calls, 2);
    }

    #[test]
    fn only_a_confirmed_absence_means_a_windows_process_is_gone() {
        for (code, text) in [(None, ""), (Some(1), "absent"), (Some(0), ""), (Some(0), "0|app"), (Some(0), "1|")] {
            let mut calls = 0;
            assert!(windows_process_identity(42, |_, _| { calls += 1; (code, text.into()) }).is_err());
            assert_eq!(calls, if code.is_none() { 2 } else { 1 });
        }
        let mut calls = 0;
        assert_eq!(windows_process_identity(42, |_, _| { calls += 1; (Some(0), "absent".into()) }), Ok(None));
        assert_eq!(calls, 1);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn exited_child_still_needs_pipe_eof_before_deadline() {
        // Model the extra copy of a write handle without leaving a helper running.
        let mut child = Command::new(env::current_exe().unwrap())
            .arg("--list")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        assert!(child.wait().unwrap().success());
        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(b"partial").unwrap();
        #[cfg(unix)]
        let handle = std::os::fd::OwnedFd::from(reader);
        #[cfg(windows)]
        let handle = std::os::windows::io::OwnedHandle::from(reader);
        child.stdout = Some(handle.into());

        let (release, signal) = std::sync::mpsc::channel::<()>();
        let holder = thread::spawn(move || {
            let _ = signal.recv_timeout(Duration::from_secs(3));
            drop(writer);
        });
        let start = Instant::now();
        let result = collect_output(child, Duration::from_millis(100), u64::MAX);
        drop(release);
        holder.join().unwrap();
        assert!(result.is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn windows_agents_skip_unix_wrappers_and_prefer_native_programs() {
        let dir = env::temp_dir().join(format!(
            "eva-doctor-launcher-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let shims = dir.join("npm");
        let native = dir.join(".local/bin");
        fs::create_dir_all(&shims).unwrap();
        fs::create_dir_all(&native).unwrap();
        let search = AgentSearch {
            windows: true, home: Some(&dir), path: Some(shims.as_os_str()), requested: None,
        };
        for name in ["claude", "codex", "omp", "pi"] {
            fs::write(shims.join(name), "#!/bin/sh\n").unwrap();
            assert_eq!(search.resolve(name), None);
            let script = shims.join(format!("{name}.cmd"));
            fs::write(&script, "@exit /b").unwrap();
            assert_eq!(search.resolve(name), Some(script));
            let exe = native.join(format!("{name}.exe"));
            fs::write(&exe, "fixture").unwrap();
            assert_eq!(search.resolve(name), Some(exe));
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn find_executable_in_dirs_prefers_pathext_shim_over_extensionless_file() {
        let unique = format!(
            "eva-doctor-which-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let dir = env::temp_dir().join(unique);
        fs::create_dir_all(&dir).expect("create temp dir");

        let bare = dir.join("agentcli");
        let cmd_shim = dir.join("agentcli.CMD");
        fs::write(&bare, "#!/bin/sh\necho bare\n").expect("write bare file");
        fs::write(&cmd_shim, "@echo off\r\necho 1.2.3\r\n").expect("write cmd shim");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&bare, fs::Permissions::from_mode(0o755));
            let _ = fs::set_permissions(&cmd_shim, fs::Permissions::from_mode(0o755));
        }

        let pathext = vec![".EXE".to_string(), ".CMD".to_string()];
        let found = find_executable_in_dirs("agentcli", &[dir.clone()], &pathext)
            .expect("should find shim");
        assert!(
            found.ends_with("agentcli.CMD"),
            "expected .CMD shim to take precedence over extensionless file, got: {found}"
        );

        let fallback = find_executable_in_dirs("agentcli", &[dir.clone()], &[])
            .expect("should find bare file without pathext");
        assert!(
            fallback.ends_with("agentcli"),
            "expected bare file when pathext is empty, got: {fallback}"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}

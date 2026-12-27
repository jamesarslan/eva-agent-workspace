//! Inspect process metadata only. No shell, process arguments, history, environment,
//! session names or arbitrary terminal targets are accepted from the network.
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

use super::{Project, Result, STALE, UNAVAILABLE};
mod outside;
mod resources;
#[cfg(any(test, windows))]
mod windows;
pub(crate) use outside::{others, screen_of};
pub(crate) use resources::WorkProcess;

pub(super) const OUTSIDE_SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "macos"));
const PANE_FIELDS: &str = "#{pid}|#{pane_id}|#{pane_pid}|#{pane_tty}|#{pane_current_command}|#{pane_dead}|#{pane_in_mode}|#{synchronize-panes}|#{pane_input_off}|#{pane_pipe}";
const READ_ONLY: &str = "Open the original terminal to interact. For direct control, start the agent in a dedicated tmux pane.";
const SHELL: &str = "Preview only. This pane can return to a shell. Start the agent with exec in a fresh pane for direct control.";
const PROTECTED: &str = "Preview only. The project requires an isolated workspace.";

pub(super) trait Machine {
    async fn discover(&self, project: &Project, outside: bool) -> Result<Snapshot>;
    async fn gpu_usage(&self) -> HashMap<u32, u8>;
    async fn preview(&self, target: &Target) -> Result<String>;
    async fn input(&self, target: &Target, text: Option<&str>) -> Result<()>;
}

pub(super) struct Host;

#[derive(Default)]
pub(super) struct Snapshot {
    pub tmux: bool,
    pub outside_unavailable: bool,
    pub sessions: Vec<Target>,
    pub sampled_at: Option<String>,
    table: Table,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Target {
    pub id: String,
    pub pid: u32,
    pub can_control: bool,
    pub can_preview: bool,
    harness: &'static str,
    pub(super) cwd: PathBuf,
    pane: Option<String>,
    reason: Option<&'static str>,
    #[serde(skip)]
    binding: Option<Pane>,
}

#[derive(Clone, Debug, Hash, PartialEq)]
struct Pane {
    server: u32,
    id: u32,
    pid: u32,
    tty: String,
    command: String,
}

impl Pane {
    fn parse(line: &str) -> Option<Self> {
        let fields: Vec<_> = line.split('|').collect();
        if fields.len() != 10 || fields[5..] != ["0"; 5] {
            return None;
        }
        let command = fields[4];
        harness(command)?;
        if !command
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return None;
        }
        let tty = fields[3].strip_prefix("/dev/")?;
        if !valid_tty(tty) {
            return None;
        }
        Some(Self {
            server: fields[0].parse().ok()?,
            id: fields[1].strip_prefix('%')?.parse().ok()?,
            pid: fields[2].parse().ok()?,
            tty: tty.into(),
            command: command.into(),
        })
    }
    fn guard(&self) -> String {
        // tmux re-evaluates this against the exact pane in its own command queue,
        // after discovery. A server restart, respawn, mode change or synced pane
        // invalidates the target rather than redirecting input.
        let checks = [
            format!("#{{==:#{{pid}},{}}}", self.server),
            format!("#{{==:#{{pane_pid}},{}}}", self.pid),
            format!("#{{==:#{{pane_current_command}},{}}}", self.command),
            "#{==:#{pane_dead},0}".into(),
            "#{==:#{pane_in_mode},0}".into(),
            "#{==:#{synchronize-panes},0}".into(),
            "#{==:#{pane_input_off},0}".into(),
            "#{==:#{pane_pipe},0}".into(),
        ];
        checks
            .into_iter()
            .reduce(|a, b| format!("#{{&&:{a},{b}}}"))
            .unwrap_or_default()
    }
    fn send(&self, text: Option<&str>) -> String {
        // Only a fixed command template and hexadecimal bytes reach tmux's parser.
        // The text never enters argv, tmux's paste buffers, logs, or a shell command.
        let keys = match text {
            None if matches!(self.command.as_str(), "omp" | "pi" | "codex" | "claude") => {
                "Escape".into()
            }
            None => "C-c".into(),
            Some(s) => {
                use std::fmt::Write;
                let mut keys = String::from("-H");
                for byte in s.bytes() {
                    let _ = write!(keys, " {byte:02x}");
                }
                keys.push_str(" 0d");
                keys
            }
        };
        format!("if-shell -F -t %{} \"{}\" \"send-keys -t %{} {} ; display-message -p delivered\" \"display-message -p stale\"\n",self.id,self.guard(),self.id,keys)
    }
}

fn valid_tty(tty: &str) -> bool {
    tty.strip_prefix("pts/")
        .or_else(|| tty.strip_prefix("ttys"))
        .or_else(|| tty.strip_prefix("tty"))
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
}

pub(super) fn harness(exe: &str) -> Option<&'static str> {
    match exe {
        "omp" => Some("omp"),
        "pi" => Some("pi"),
        "codex" | "codex-cli" => Some("codex"),
        "claude" | "claude-code" => Some("claude"),
        "openclaw" | "openclaw-tui" => Some("openclaw"),
        "hermes" | "hermes-agent" => Some("hermes"),
        "freehand" => Some("freehand"),
        "gemini" => Some("gemini"),
        "opencode" => Some("opencode"),
        "agy" => Some("agy"),
        _ => None,
    }
}

#[derive(Debug)]
struct Process {
    pid: u32,
    parent: u32,
    group: u32,
    foreground: u32,
    tty: String,
    cpu_percent: Option<f64>,
    rss_bytes: Option<u64>,
    start: String,
    exe: String,
}

impl Process {
    fn parse(line: &str, uid: u32) -> Option<Self> {
        let mut words = line.split_ascii_whitespace();
        let pid = words.next()?.parse().ok()?;
        let parent = words.next()?.parse().ok()?;
        if words.next()?.parse::<u32>().ok()? != uid {
            return None;
        }
        let group = words.next()?.parse().ok()?;
        let foreground = words.next()?.parse().unwrap_or(0);
        let tty = words.next()?.to_owned();
        let cpu_percent = words
            .next()?
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.0);
        let rss_bytes = words
            .next()?
            .parse::<u64>()
            .ok()
            .and_then(|n| n.checked_mul(1024));
        let start = words.by_ref().take(5).collect::<Vec<_>>().join(" ");
        let name = words.collect::<Vec<_>>().join(" ");
        let exe = Path::new(&name).file_name()?.to_str()?.to_owned();
        Some(Self {
            pid,
            parent,
            group,
            foreground,
            tty,
            cpu_percent,
            rss_bytes,
            start,
            exe,
        })
    }
    fn foreground(&self) -> bool {
        self.group > 0 && self.group == self.foreground && valid_tty(&self.tty)
    }
}

type Table = BTreeMap<u32, Process>;
fn ancestor(table: &Table, p: &Process, check: impl Fn(&Process) -> bool) -> bool {
    let mut next = p.parent;
    for _ in 0..64 {
        let Some(row) = table.get(&next) else { break };
        if check(row) {
            return true;
        }
        if row.pid == row.parent {
            break;
        }
        next = row.parent;
    }
    false
}

/// The tmux pane in which this program is the one in front.
fn pane_of(table: &Table, p: &Process, panes: &[Pane]) -> Option<Pane> {
    let mine = |pane: &&Pane| {
        p.foreground()
            && pane.tty == p.tty
            && pane.command == p.exe
            && (pane.pid == p.pid || ancestor(table, p, |row| row.pid == pane.pid))
    };
    panes.iter().find(mine).cloned()
}

fn target(
    project: &Project,
    table: &Table,
    p: &Process,
    cwd: PathBuf,
    panes: &[Pane],
) -> Option<Target> {
    let harness = harness(&p.exe)?;
    if !project.owns(&cwd)
        || cwd.to_str()?.chars().any(char::is_control)
        || ancestor(table, p, |row| {
            row.pid == std::process::id() || row.exe == "eva-d"
        })
    {
        return None;
    }
    let binding = pane_of(table, p, panes);
    // Only the pane's original program can receive input. A shell waiting behind
    // an interactive agent must never inherit bytes if the foreground agent exits.
    let can_control = !project.sandbox
        && binding
            .as_ref()
            .is_some_and(|pane| pane.pid == p.pid && p.group == p.pid);
    let mut key = DefaultHasher::new();
    (&project.id, &cwd, p.pid, &p.start, &p.exe, &p.tty, &binding).hash(&mut key);
    let reason = if binding.is_none() {
        Some(READ_ONLY)
    } else if project.sandbox {
        Some(PROTECTED)
    } else if !can_control {
        Some(SHELL)
    } else {
        None
    };
    Some(Target {
        id: format!("{:016x}", key.finish()),
        pid: p.pid,
        harness,
        cwd,
        pane: binding.as_ref().map(|pane| format!("%{}", pane.id)),
        can_control,
        can_preview: binding.is_some(),
        reason,
        binding,
    })
}

pub(super) fn tmux() -> Option<&'static str> {
    [
        "/usr/bin/tmux",
        "/opt/homebrew/bin/tmux",
        "/usr/local/bin/tmux",
        "/bin/tmux",
    ]
    .into_iter()
    .find(|p| Path::new(p).is_file())
}

pub(super) async fn command(tool: &str, args: &[&str], input: Option<&str>, limit: usize) -> Result<Vec<u8>> {
    let (data, fine) = finished(tool, args, input, limit).await?;
    if fine { Ok(data) } else { Err(UNAVAILABLE) }
}

/// The output of a command that ended in time, and whether it calls itself successful.
async fn finished(tool: &str, args: &[&str], input: Option<&str>, limit: usize) -> Result<(Vec<u8>, bool)> {
    let run = async {
        let mut cmd = Command::new(tool);
        crate::hide_console_window_tokio(&mut cmd);
        cmd.args(args)
            .env("LC_ALL", "C")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        cmd.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = cmd.spawn().map_err(|_| UNAVAILABLE)?;
        if let Some(text) = input {
            let mut pipe = child.stdin.take().ok_or(UNAVAILABLE)?;
            pipe.write_all(text.as_bytes())
                .await
                .map_err(|_| UNAVAILABLE)?;
        }
        let mut buf = Vec::new();
        child
            .stdout
            .take()
            .ok_or(UNAVAILABLE)?
            .take(limit as u64 + 1)
            .read_to_end(&mut buf)
            .await
            .map_err(|_| UNAVAILABLE)?;
        if buf.len() > limit {
            return Err(UNAVAILABLE);
        }
        let fine = child.wait().await.map_err(|_| UNAVAILABLE)?.success();
        Ok((buf, fine))
    };
    tokio::time::timeout(Duration::from_secs(3), run)
        .await
        .map_err(|_| UNAVAILABLE)?
}

async fn process_table() -> Result<Table> {
    let uid = command("/usr/bin/id", &["-u"], None, 64).await?;
    let uid = std::str::from_utf8(&uid).map_err(|_| UNAVAILABLE)?.trim();
    read_processes(uid, ["-U", uid]).await
}

async fn read_processes(uid: &str, selector: [&str; 2]) -> Result<Table> {
    let data = command(
        "/bin/ps",
        &[
            "-ww",
            selector[0],
            selector[1],
            "-o",
            "pid=,ppid=,uid=,pgid=,tpgid=,tty=,pcpu=,rss=,lstart=,comm=",
        ],
        None,
        4 * 1024 * 1024,
    )
    .await?;
    let uid = uid.parse().map_err(|_| UNAVAILABLE)?;
    Ok(String::from_utf8_lossy(&data)
        .lines()
        .filter_map(|line| Process::parse(line, uid))
        .map(|p| (p.pid, p))
        .collect())
}

// Keep the real process test scoped to its own disposable agent. No discovery,
// tmux, GPU queries or other local processes participate in this test.
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
pub(crate) async fn sample_test_child(
    work: Vec<(String, std::sync::Weak<WorkProcess>)>,
) -> serde_json::Value {
    let uid = command("/usr/bin/id", &["-u"], None, 64).await.unwrap();
    let pid = work[0].1.upgrade().unwrap().pid.to_string();
    let table = read_processes(std::str::from_utf8(&uid).unwrap().trim(), ["-p", &pid])
        .await
        .unwrap();
    let snapshot = Snapshot {
        table,
        ..Default::default()
    };
    serde_json::json!(snapshot.resources(work, &HashMap::new(), std::process::id()))
}

// ps, lsof and /proc can describe agents from unrelated projects. Never
// open one of their directories to find out whether it matches. Check the
// OS-reported path first, then verify the resolved path before returning it.
fn checked_folder(
    project: &Project,
    cwd: &Path,
    resolve: impl FnOnce(&Path) -> std::io::Result<PathBuf>,
) -> Option<PathBuf> {
    if !cwd.is_absolute()
        || !project.owns(cwd)
        || cwd
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        || cwd.to_str()?.chars().any(char::is_control)
    {
        return None;
    }
    let path = resolve(cwd).ok()?;
    (path == cwd && project.owns(&path)).then_some(path)
}

#[cfg(target_os = "linux")]
async fn folders(pids: &[u32]) -> Result<HashMap<u32, PathBuf>> {
    let mut result = HashMap::new();
    for pid in pids {
        if let Ok(path) = std::fs::read_link(format!("/proc/{pid}/cwd")) {
            result.insert(*pid, path);
        }
    }
    Ok(result)
}

#[cfg(target_os = "macos")]
async fn folders(pids: &[u32]) -> Result<HashMap<u32, PathBuf>> {
    if pids.is_empty() {
        return Ok(HashMap::new());
    }
    let list = pids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let data = command(
        "/usr/sbin/lsof",
        &["-nP", "-a", "-p", &list, "-d", "cwd", "-F0pn"],
        None,
        1024 * 1024,
    )
    .await?;
    let mut result = HashMap::new();
    let mut current = None;
    for field in data.split(|b| *b == 0) {
        let Ok(value) = std::str::from_utf8(field) else {
            current = None;
            continue;
        };
        let value = value.trim_start_matches('\n');
        if let Some(pid) = value.strip_prefix('p') {
            current = pid.parse::<u32>().ok()
        }
        if let (Some(pid), Some(folder)) = (current, value.strip_prefix('n')) {
            result.insert(pid, PathBuf::from(folder));
        }
    }
    Ok(result)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
async fn folders(_: &[u32]) -> Result<HashMap<u32, PathBuf>> {
    Ok(HashMap::new())
}

fn scrub(text: &str) -> String {
    let mut rows = Vec::new();
    let mut private_block = false;
    for line in text.lines().take(100) {
        let lower = line.to_ascii_lowercase();
        if lower.contains("-----begin") {
            private_block = true;
        }
        if private_block {
            if lower.contains("-----end") {
                private_block = false;
            }
            rows.push("[private line hidden]".to_string());
            continue;
        }
        let private = [
            "bearer ",
            "authorization",
            "password",
            "secret",
            "_key",
            "api-key",
            "access token",
            "api key",
            "gho_",
            "ghs_",
            "xoxa-",
            "xoxs-",
            "_token",
            "token=",
            "token:",
            "-----begin",
            "cookie:",
            "ghp_",
            "github_pat_",
            "sk-",
            "xoxb-",
            "xoxp-",
            "akia",
            "ssh-rsa",
            "ssh-ed25519",
        ];
        if private.iter().any(|k| lower.contains(k))
            || line.split_whitespace().any(|s| {
                s.len() >= 40
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_./+=".contains(&b))
            })
        {
            rows.push("[private line hidden]".to_string());
        } else {
            rows.push(
                line.chars()
                    .filter(|c| {
                        !c.is_control()
                            && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                    })
                    .take(360)
                    .collect(),
            );
        }
    }
    rows.join("\n").trim_end().chars().take(18000).collect()
}

/// The text of a pane, as long as it is still the one that was found.
async fn capture(pane: &Pane) -> Result<String> {
    let output = command(
        tmux().ok_or(STALE)?,
        &[
            "if-shell",
            "-F",
            "-t",
            &format!("%{}", pane.id),
            &pane.guard(),
            &format!("capture-pane -p -t %{}", pane.id),
            "display-message -p changed",
        ],
        None,
        96 * 1024,
    )
    .await
    .map_err(|_| STALE)?;
    if output == b"changed\n" {
        return Err(STALE);
    }
    Ok(scrub(&String::from_utf8_lossy(&output)))
}

impl Machine for Host {
    async fn discover(&self, project: &Project, outside: bool) -> Result<Snapshot> {
        if !OUTSIDE_SUPPORTED {
            return Ok(Snapshot {
                sampled_at: cfg!(windows).then(crate::db::now_iso),
                outside_unavailable: outside,
                ..Default::default()
            });
        }
        let table = process_table().await?;
        let sampled_at = Some(crate::db::now_iso());
        if !outside {
            return Ok(Snapshot {
                table,
                sampled_at,
                ..Default::default()
            });
        }
        let pids: Vec<_> = table
            .values()
            .filter(|p| harness(&p.exe).is_some())
            .take(256)
            .map(|p| p.pid)
            .collect();
        let (paths, server) = tokio::join!(folders(&pids), async {
            let tool = tmux()?;
            command(
                tool,
                &["list-panes", "-a", "-F", PANE_FIELDS],
                None,
                128 * 1024,
            )
            .await
            .ok()
        });
        // A disappearing external process can make lsof fail on macOS.
        // The process table still verifies our own live Work children.
        let Ok(paths) = paths else {
            return Ok(Snapshot {
                outside_unavailable: true,
                table,
                sampled_at,
                ..Default::default()
            });
        };
        let panes = server
            .as_ref()
            .map(|buf| {
                String::from_utf8_lossy(buf)
                    .lines()
                    .filter_map(Pane::parse)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut rows = Vec::new();
        for pid in pids {
            if let (Some(p), Some(cwd)) = (table.get(&pid), paths.get(&pid)) {
                let Some(cwd) = checked_folder(project, cwd, Path::canonicalize) else {
                    continue;
                };
                if let Some(t) = target(project, &table, p, cwd, &panes) {
                    rows.push(t)
                }
            }
        }
        Ok(Snapshot {
            tmux: server.is_some(),
            outside_unavailable: false,
            sessions: rows,
            sampled_at,
            table,
        })
    }

    async fn gpu_usage(&self) -> HashMap<u32, u8> {
        if !cfg!(target_os = "linux") {
            return HashMap::new();
        }
        let Some(tool) = ["/usr/bin/nvidia-smi", "/usr/lib/wsl/lib/nvidia-smi"]
            .into_iter()
            .find(|p| Path::new(p).is_file())
        else {
            return HashMap::new();
        };
        let output = command(tool, &["pmon", "-c", "1", "-s", "u"], None, 256 * 1024)
            .await
            .unwrap_or_default();
        resources::gpu_usage(&String::from_utf8_lossy(&output))
    }
    async fn preview(&self, target: &Target) -> Result<String> {
        capture(target.binding.as_ref().ok_or(STALE)?).await
    }
    async fn input(&self, target: &Target, text: Option<&str>) -> Result<()> {
        let pane = target
            .binding
            .as_ref()
            .filter(|p| p.pid == target.pid && target.can_control)
            .ok_or(STALE)?;
        let output = command(
            tmux().ok_or(STALE)?,
            &["source-file", "-"],
            Some(&pane.send(text)),
            128,
        )
        .await
        .map_err(|_| STALE)?;
        if output != b"delivered\n" {
            return Err(STALE);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope() -> Project {
        Project {
            id: "demo".into(),
            folder: PathBuf::from("repo"),
            children: Vec::new(),
            exact_folder: false,
            actor: "owner".into(),
            sandbox: false,
        }
    }
    #[test]
    fn checks_the_project_boundary_before_resolving_process_folders() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let mut p = scope();
        p.folder = base.join("project");
        p.children.push(p.folder.join("private"));
        let never = |_: &Path| -> std::io::Result<PathBuf> { panic!("opened a different folder") };
        for other in [
            base.join("project-copy"),
            base.join("private"),
            p.folder.join("private/src"),
            p.folder.join("../other"),
            p.folder.join("note\n"),
            PathBuf::from("project"),
        ] {
            assert!(checked_folder(&p, &other, never).is_none());
        }
        let src = p.folder.join("src");
        let mirror = |cwd: &Path| Ok(cwd.to_owned());
        assert_eq!(checked_folder(&p, &src, mirror), Some(src.clone()));
        assert!(checked_folder(&p, &src, |_| Ok(base.join("elsewhere"))).is_none());
        p.exact_folder = true;
        assert!(checked_folder(&p, &src, never).is_none());
        assert_eq!(
            checked_folder(&p, &p.folder, mirror),
            Some(p.folder.clone())
        );
    }

    fn process() -> Process {
        Process::parse(
            "1011 65 600 1011 1011 pts/4 15.4 6144 Mon Jan 12 03:04:05 2026 /opt/bin/omp",
            600,
        )
        .unwrap()
    }
    fn pane() -> Pane {
        Pane::parse("65|%7|1011|/dev/pts/4|omp|0|0|0|0|0").unwrap()
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn watch_measures_an_attached_launcher_and_only_its_test_child() {
        use std::sync::Arc;
        use tokio::io::{AsyncBufReadExt, BufReader};

        // The pipe keeps both fixtures alive. Closing it also lets the
        // grandchild exit if an assertion fails before the normal shutdown.
        let mut launcher = Command::new("/bin/sh")
            .args(["-c", "exec 3<&0; /bin/cat <&3 >/dev/null & echo $!; wait"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let owner = Arc::new(WorkProcess::capture(&launcher).unwrap());
        let mut lines = BufReader::new(launcher.stdout.take().unwrap()).lines();
        let pid: u32 = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .parse()
            .unwrap();
        let uid = command("/usr/bin/id", &["-u"], None, 64).await.unwrap();
        let pids = format!("{},{pid}", owner.pid);
        let table = read_processes(std::str::from_utf8(&uid).unwrap().trim(), ["-p", &pids])
            .await
            .unwrap();
        let expected = table[&pid].rss_bytes.unwrap();
        let total = table[&owner.pid].rss_bytes.unwrap() + expected;
        let snapshot = Snapshot {
            table,
            ..Default::default()
        };
        let work = vec![("demo".into(), Arc::downgrade(&owner))];
        let rows = serde_json::json!(snapshot.resources(work, &HashMap::new(), std::process::id()));
        drop(launcher.stdin.take());
        tokio::time::timeout(Duration::from_secs(10), launcher.wait())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rows[0]["processes"], 2);
        assert_eq!(rows[0]["rss_bytes"], total);
        assert_eq!(rows[0]["children"]["rss_bytes"], expected);
        assert!(rows[0]["children"]["gpu_percent"].is_null());
        eprintln!("Test tree measured {total} resident bytes, including {expected} in its child");
    }

    #[test]
    fn only_owned_harness_processes_below_the_selected_project_are_listed() {
        let line = "234 1 601 234 -1 ? 0.0 1024 Tue Jan 13 02:35:10 2026 claude";
        assert!(Process::parse(line, 600).is_none());
        let p = Process::parse(line, 601).unwrap();
        let db = Table::new();
        let child = target(&scope(), &db, &p, PathBuf::from("repo/sub"), &[]).unwrap();
        assert_eq!(child.harness, "claude");
        assert!(!child.can_control && !child.can_preview && child.pane.is_none());
        let mut parent = scope();
        parent.children.push("repo/sub".into());
        assert!(target(&parent, &db, &p, PathBuf::from("repo/sub"), &[]).is_none());
        assert!(target(&parent, &db, &p, PathBuf::from("repo/sub/src"), &[]).is_none());
        assert!(target(&parent, &db, &p, PathBuf::from("repo/sub-copy"), &[]).is_some());
        assert!(target(&scope(), &db, &p, PathBuf::from("repo-other"), &[]).is_none());
        let mut p = process();
        p.exe = "zsh".into();
        assert!(target(&scope(), &db, &p, PathBuf::from("repo"), &[]).is_none());
        p.exe = "freehand".into();
        let owner = Process::parse(
            "65 1 600 65 0 ?? 1.0 4096 Sat Jan 17 20:00:00 2026 /opt/bin/eva-d",
            600,
        )
        .unwrap();
        assert!(target(
            &scope(),
            &Table::from([(65, owner)]),
            &p,
            PathBuf::from("repo"),
            &[]
        )
        .is_none());
    }
    #[test]
    fn attached_agent_under_a_shell_only_allows_preview() {
        let p = process();
        let shell = Process::parse(
            "65 1 600 65 1011 pts/4 1.0 4096 Sat Jan 17 20:00:00 2026 /bin/sh",
            600,
        )
        .unwrap();
        let db = Table::from([(65, shell)]);
        let mut wrapped = pane();
        wrapped.pid = 65;
        let child = target(&scope(), &db, &p, PathBuf::from("repo"), &[wrapped]).unwrap();
        assert!(child.can_preview && !child.can_control);
        let mut sandbox = scope();
        sandbox.sandbox = true;
        let isolated = target(&sandbox, &db, &p, PathBuf::from("repo"), &[pane()]).unwrap();
        assert!(isolated.can_preview && !isolated.can_control);
        let mut p = p;
        p.foreground = 65;
        let switched = target(&scope(), &db, &p, PathBuf::from("repo"), &[pane()]).unwrap();
        assert!(!switched.can_preview && !switched.can_control);
    }
    #[test]
    fn dedicated_pane_identity_includes_start_server_and_cwd() {
        let mut p = process();
        let get = |p: &Process, cwd: &str, pane: Pane| {
            target(&scope(), &Table::new(), p, PathBuf::from(cwd), &[pane]).unwrap()
        };
        let original = get(&p, "repo", pane());
        assert!(original.can_preview && original.can_control);
        assert_eq!(original.pane.as_deref(), Some("%7"));
        assert_ne!(original.id, get(&p, "repo/sub", pane()).id);
        let mut restarted = pane();
        restarted.server += 1;
        assert_ne!(original.id, get(&p, "repo", restarted).id);
        p.start.push('1');
        assert_ne!(original.id, get(&p, "repo", pane()).id);
        let mut mismatched = pane();
        mismatched.tty = "pts/5".into();
        assert!(!get(&p, "repo", mismatched).can_preview);
        let mut other = pane();
        other.command = "codex".into();
        assert!(!get(&p, "repo", other).can_control);
    }
    #[test]
    fn reject_modes_synchronized_panes_pipes_and_shell_commands() {
        for flag in 0..5 {
            let mut fields = ["0"; 5];
            fields[flag] = "1";
            assert!(
                Pane::parse(&format!("65|%7|1011|/dev/pts/4|omp|{}", fields.join("|"))).is_none()
            );
        }
        for arg in ["bash", "fish", "tmux", "node", "omp;", "omp\n", "%1", ""] {
            assert!(Pane::parse(&format!("65|%7|1011|/dev/ttys012|{arg}|0|0|0|0|0")).is_none());
        }
        let mac = Pane::parse("65|%7|1011|/dev/ttys012|omp|0|0|0|0|0").unwrap();
        assert_eq!(mac.tty, "ttys012");
        let text = mac.send(Some("Hello ; #{pid} å"));
        assert!(!text.contains("Hello"));
        assert!(text.contains("48 65 6c 6c 6f 20 3b 20 23 7b 70 69 64 7d 20 c3 a5 0d"));
        assert!(mac.send(None).contains("Escape"));
        assert!(text.contains("pane_current_command"));
        assert!(text.contains("synchronize-panes"));
    }
    #[test]
    fn screen_filter_bounds_text_and_hides_credentials() {
        let sample =
            scrub("Continue…\nAuthorization: Bearer synthetic\nvalue\x1b\u{202e}\npassword=demo\n");
        assert_eq!(
            sample,
            "Continue…\n[private line hidden]\nvalue\n[private line hidden]"
        );
        assert!(scrub(&"a ".repeat(20_000)).chars().count() <= 360);
        assert!(scrub(&"line\n".repeat(500)).lines().count() <= 100);
    }
}

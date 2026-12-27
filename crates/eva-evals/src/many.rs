//! How much memory and how many threads many agents need when they work at the same time.
//!
//! Every agent gets a job from a scripted server ([`server`]): a command with a long output, a big
//! file, then small files and text until its conversation is as long as asked. The server holds all
//! agents in the same moment, and only then the program under test is measured with everything it
//! started. The server is a program of its own, so nothing it needs is counted.

pub mod sample;
pub mod server;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use eva_endpoints::{Transport, UreqTransport};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tempfile::TempDir;

use crate::Agent;
use sample::Use;
use server::{job_words, start_words, Phase, State};

/// Small files in the project. No agent reads one of them twice.
const PARTS: usize = 128;
/// Eva hands out at most this many helpers in one step.
const HELPERS: usize = 4;
/// Nothing new for this long means that no more agents come.
const QUIET: Duration = Duration::from_secs(12);
const LONGEST: Duration = Duration::from_secs(600);

static STOPPED: AtomicBool = AtomicBool::new(false);

/// End the measurement soon. The programs under test have groups of their own, so Ctrl-C does not
/// reach them, and the measurement ends them on its way out.
pub fn stop() {
    STOPPED.store(true, Ordering::Relaxed);
}

/// Sleeps, unless the measurement was stopped.
fn nap(time: Duration) -> Result<(), String> {
    let until = Instant::now() + time;
    loop {
        if STOPPED.load(Ordering::Relaxed) {
            return Err("stopped, and the programs that were measured are ended".into());
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

/// What to measure.
#[derive(Debug, Clone)]
pub struct ManyRun {
    /// The `eva-d` program to measure, with Work sessions and with helpers.
    pub eva_d: Option<PathBuf>,
    /// Other agent programs. See [`Agent`]. They find the server's address in `EVAL_SERVER`.
    pub agents: Vec<Agent>,
    pub counts: Vec<usize>,
    /// Tokens of each conversation, at four bytes a token.
    pub tokens: u64,
    /// How many requests the server says it answers at once. Without it as many as there are agents.
    pub places: Option<usize>,
    /// This program, which is also the scripted server.
    pub measurer: PathBuf,
}

/// One program with one number of agents.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManyRow {
    pub who: String,
    /// Agents that were asked for.
    pub agents: usize,
    /// Agents that worked at the same time.
    pub reached: usize,
    /// How long their conversations were, on average.
    pub tokens: u64,
    pub seconds: u64,
    /// Before any agent began. Unknown for a program that starts with its agents.
    pub at_rest: Option<Use>,
    pub outputs: Option<Use>,
    pub waiting: Option<Use>,
    pub answering: Option<Use>,
    /// Two seconds after the last agent finished.
    pub finished: Option<Use>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManyReport {
    pub system: String,
    pub tokens: u64,
    pub rows: Vec<ManyRow>,
}

/// Measure all programs with all numbers of agents. `said` hears of each finished row.
pub fn run_many(run: &ManyRun, mut said: impl FnMut(&ManyRow)) -> Result<ManyReport, String> {
    let mut rows = Vec::new();
    let mut add = |row: ManyRow| {
        said(&row);
        rows.push(row);
    };
    for &count in &run.counts {
        if let Some(eva_d) = &run.eva_d {
            add(eva(run, eva_d, count, false)?);
            if count > 0 {
                add(eva(run, eva_d, count, true)?);
            }
        }
        for agent in &run.agents {
            add(other(run, agent, count)?);
        }
    }
    Ok(ManyReport { system: std::env::consts::OS.into(), tokens: run.tokens, rows })
}

/// A program that is stopped, with what it started, when this is dropped.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        crate::script::stop_group(&mut self.0);
        let _ = self.0.wait();
    }
}

fn start(command: &mut Command) -> Result<Running, String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let name = command.get_program().to_string_lossy().into_owned();
    command.spawn().map(Running).map_err(|e| format!("could not start {name}: {e}"))
}

struct SlowServer {
    port: u16,
    _process: Running,
}

impl SlowServer {
    fn start(run: &ManyRun, places: usize) -> Result<Self, String> {
        let mut process = start(
            Command::new(&run.measurer)
                .args(["slow-server", "--tokens", &run.tokens.to_string(), "--places", &places.to_string()])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped()),
        )?;
        let mut line = String::new();
        let out = process.0.stdout.take().ok_or("the scripted server has no output")?;
        BufReader::new(out).read_line(&mut line).map_err(|e| e.to_string())?;
        let port = line.trim().parse().map_err(|_| "the scripted server did not start")?;
        Ok(Self { port, _process: process })
    }

    fn address(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    fn state(&self) -> Result<State, String> {
        let url = format!("http://127.0.0.1:{}/measure/state", self.port);
        let got = UreqTransport.request("GET", &url, &BTreeMap::new(), None, Duration::from_secs(10));
        serde_json::from_slice(&got.body).map_err(|_| "the scripted server does not answer".into())
    }

    fn go_on(&self, phase: Phase) {
        let url = format!("http://127.0.0.1:{}/measure/go/{}", self.port, phase.name());
        UreqTransport.request("POST", &url, &BTreeMap::new(), Some(b"{}"), Duration::from_secs(10));
    }

    /// Wait until `count` gives `wanted`, or no more come.
    fn wait(&self, wanted: usize, count: impl Fn(&State) -> usize, failed: &mut dyn FnMut() -> Option<String>) -> Result<State, String> {
        let began = Instant::now();
        let mut last = (State::default(), Instant::now());
        loop {
            let state = self.state()?;
            if count(&state) >= wanted {
                return Ok(state);
            }
            if state != last.0 {
                last = (state, Instant::now());
            } else if count(&state) > 0 && last.1.elapsed() > QUIET {
                return Ok(state);
            }
            if let Some(why) = failed() {
                return Err(why);
            }
            if began.elapsed() > LONGEST || last.1.elapsed() > QUIET * 5 {
                return Err(format!("the agents did not go on: {}", json!(last.0)));
            }
            nap(Duration::from_millis(100))?;
        }
    }
}

/// Hold the agents in each phase, and measure `pid` there.
fn phases(server: &SlowServer, pid: u32, row: &mut ManyRow, mut failed: impl FnMut() -> Option<String>) -> Result<(), String> {
    let began = Instant::now();
    // A program without sub-agents only waits for its own answer.
    let held = row.agents.max(1);
    for phase in Phase::ALL {
        if row.agents == 0 && phase == Phase::Outputs {
            continue;
        }
        let state = server.wait(held, |s| s.held.get(&phase).copied().unwrap_or(0), &mut failed)?;
        nap(Duration::from_secs(1))?;
        let used = Some(sample::measure(pid)?);
        match phase {
            Phase::Outputs => row.outputs = used,
            Phase::Waiting => {
                row.waiting = used;
                row.reached = if row.agents == 0 { 0 } else { state.held.get(&phase).copied().unwrap_or(0) };
                row.tokens = state.tokens;
            }
            Phase::Answering => row.answering = used,
        }
        server.go_on(phase);
    }
    row.seconds = began.elapsed().as_secs();
    Ok(())
}

impl ManyRow {
    fn new(who: String, agents: usize) -> Self {
        Self { who, agents, reached: 0, tokens: 0, seconds: 0, at_rest: None, outputs: None, waiting: None, answering: None, finished: None }
    }
}

/// The project all agents work in.
fn project(folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let text = |name: &str, bytes: usize| -> String {
        let mut text = String::with_capacity(bytes + 100);
        let mut line = 0_usize;
        while text.len() < bytes {
            line += 1;
            text.push_str(&format!("{name} line {line}: the measured value is {}\n", line * 7919 % 99_991));
        }
        text
    };
    for name in ["output.txt", "big.txt"] {
        std::fs::write(folder.join(name), text(name, 4 << 20))?;
    }
    for part in 0..PARTS {
        let name = format!("part-{part}.txt");
        std::fs::write(folder.join(&name), text(&name, 20_000))?;
    }
    Ok(())
}

fn free_port() -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

/// Eva in empty folders of its own, with the scripted server as its only model.
struct Eva {
    address: String,
    project: String,
    process: Running,
    folder: TempDir,
}

const TOKEN: &str = "demo-token-only-for-measuring-0123456789";
const LEVEL: &str = r#"{"level": "balanced", "set_at": "2026-01-01T00:00:00Z", "set_from": "setup"}"#;

impl Eva {
    fn start(program: &Path, server: &SlowServer) -> Result<Self, String> {
        let say = |e: std::io::Error| format!("could not prepare Eva's folders: {e}");
        let folder = tempfile::tempdir().map_err(say)?;
        let (home, data) = (folder.path().join("home"), folder.path().join("data"));
        std::fs::create_dir_all(&data).map_err(say)?;
        project(&home.join("demo-repo")).map_err(say)?;
        let port = free_port().map_err(say)?;
        std::fs::write(data.join("secrets.env"), format!("EVA_API_BEARER_TOKEN={TOKEN}\n")).map_err(say)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(data.join("secrets.env"), std::fs::Permissions::from_mode(0o600)).map_err(say)?;
        }
        std::fs::write(data.join("eva.toml"), settings(port, &server.address())).map_err(say)?;
        // What a new Eva gets from `eva setup`: Work may run plain commands in its project.
        std::fs::write(data.join("work-level.json"), LEVEL).map_err(say)?;
        let log = std::fs::File::create(folder.path().join("eva-d.log")).map_err(say)?;
        let process = start(
            Command::new(program)
                .env_clear()
                .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
                .env("HOME", &home)
                .env("USERPROFILE", &home)
                .env("EVA_HOME", &data)
                .env("TMPDIR", folder.path())
                .stdin(Stdio::null())
                .stderr(log.try_clone().map_err(say)?)
                .stdout(log),
        )?;
        let mut eva = Self { address: format!("http://127.0.0.1:{port}"), project: String::new(), process, folder };
        let began = Instant::now();
        while eva.ask("GET", "/api/health", None).is_err() {
            if let Some(why) = eva.ended() {
                return Err(why);
            }
            if began.elapsed() > Duration::from_secs(60) {
                return Err(format!("Eva did not start: {}", eva.log()));
            }
            nap(Duration::from_millis(100))?;
        }
        let added = eva.ask("POST", "/api/local/projects", Some(json!({"folder": home.join("demo-repo")})))?;
        eva.project = added["project"]["id"].as_str().ok_or("Eva did not add the project")?.into();
        Ok(eva)
    }

    fn ask(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
        let headers = BTreeMap::from([
            ("Authorization".to_string(), format!("Bearer {TOKEN}")),
            ("Content-Type".to_string(), "application/json".to_string()),
        ]);
        let body = body.map(|b| b.to_string());
        let url = format!("{}{path}", self.address);
        let got = UreqTransport.request(method, &url, &headers, body.as_deref().map(str::as_bytes), Duration::from_secs(60));
        if !(200..300).contains(&got.status) {
            return Err(format!("Eva answered {path} with {}: {}", got.status, String::from_utf8_lossy(&got.body)));
        }
        Ok(serde_json::from_slice(&got.body).unwrap_or_default())
    }

    fn session(&self, prompt: &str) -> Result<(), String> {
        self.ask("POST", "/api/local/work-sessions", Some(json!({
            "project_id": self.project, "harness": "eva", "preset": "lane:slow", "native_tools": true,
            "trust_mode": "smart", "session_only": true, "prompt": prompt,
        }))).map(|_| ())
    }

    fn log(&self) -> String {
        let log = std::fs::read_to_string(self.folder.path().join("eva-d.log")).unwrap_or_default();
        log.lines().rev().take(5).collect::<Vec<_>>().join(" | ")
    }

    fn ended(&mut self) -> Option<String> {
        let ended = self.process.0.try_wait().ok()??;
        Some(format!("Eva ended with {ended}: {}", self.log()))
    }
}

fn settings(port: u16, server: &str) -> String {
    let off: String = ["tier1_vertex_adc", "tier2_windows_gpu", "tier3_codex_wrapper", "tier4_fedora_local"]
        .iter().map(|tier| format!("[models.{tier}]\nenabled = false\n")).collect();
    format!(
        "chat_engine = \"harness\"\n[server]\nbind = \"127.0.0.1:{port}\"\n[routines]\nmorning_brief_enabled = false\n\
         adc_health_monitor_enabled = false\ncustom_enabled = false\n{off}[[lanes]]\nid = \"slow\"\nlabel = \"Slow\"\n\
         kind = \"openai\"\nenabled = true\nbase_url = \"{server}\"\nmodel = \"demo-model\"\ntimeout_secs = 900\n"
    )
}

fn eva(run: &ManyRun, program: &Path, count: usize, helpers: bool) -> Result<ManyRow, String> {
    let server = SlowServer::start(run, run.places.unwrap_or(count.max(1)))?;
    let mut eva = Eva::start(program, &server)?;
    let who = match (count, helpers) {
        (0, _) => "Eva",
        (_, false) => "Eva, Work sessions",
        (_, true) => "Eva, helpers",
    };
    let mut row = ManyRow::new(who.into(), count);
    nap(Duration::from_secs(2))?;
    let pid = eva.process.0.id();
    row.at_rest = Some(sample::measure(pid)?);
    if count == 0 {
        return Ok(row);
    }
    if helpers {
        for first in (1..=count).step_by(HELPERS) {
            eva.session(&start_words(first, HELPERS.min(count + 1 - first)))?;
        }
    } else {
        for n in 1..=count {
            eva.session(&job_words(n))?;
        }
    }
    phases(&server, pid, &mut row, || eva.ended())?;
    server.wait(row.reached, |s| s.finished, &mut || None)?;
    nap(Duration::from_secs(2))?;
    row.finished = Some(sample::measure(pid)?);
    Ok(row)
}

fn other(run: &ManyRun, agent: &Agent, count: usize) -> Result<ManyRow, String> {
    let server = SlowServer::start(run, run.places.unwrap_or(count.max(1)))?;
    let folder = tempfile::tempdir().map_err(|e| e.to_string())?;
    let work = folder.path().join("demo-repo");
    project(&work).map_err(|e| e.to_string())?;
    let log_path = folder.path().join("agent.log");
    let log = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
    let mut process = start(
        Command::new(&agent.program)
            .arg(start_words(1, count))
            .current_dir(&work)
            .env("EVAL_SERVER", server.address())
            .env("EVAL_SESSION_DIR", folder.path())
            .stdin(Stdio::null())
            .stderr(log.try_clone().map_err(|e| e.to_string())?)
            .stdout(log),
    )?;
    let mut row = ManyRow::new(agent.name.clone(), count);
    let pid = process.0.id();
    phases(&server, pid, &mut row, || {
        let ended = process.0.try_wait().ok()??;
        let log = std::fs::read_to_string(&log_path).unwrap_or_default();
        let tail: Vec<_> = log.lines().rev().take(5).collect();
        Some(format!("{} ended with {ended}: {}", agent.name, tail.join(" | ")))
    })?;
    Ok(row)
}

/// Be the scripted server: print the port, then answer until whoever started this program ends.
pub fn slow_server(tokens: u64, places: usize) -> Result<(), String> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    println!("{}", listener.local_addr().map_err(|e| e.to_string())?.port());
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    std::thread::spawn(move || server::serve(listener, tokens, places));
    // The input closes when the program that measures is gone.
    let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
    Ok(())
}

fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / 1_000_000.0
}

/// One line for people, printed as soon as the row is there.
pub fn format_row(row: &ManyRow) -> String {
    let cell = |used: Option<Use>| used.map_or_else(|| "-".to_string(), |u| format!("{:.0} MB, {}", megabytes(u.memory), u.threads));
    format!(
        "{:<20} {:>6} {:>7} {:>7} {:>13} {:>13} {:>13} {:>13} {:>13} {:>5}\n",
        row.who, row.agents, row.reached, row.tokens,
        cell(row.at_rest), cell(row.outputs), cell(row.waiting), cell(row.answering), cell(row.finished),
        row.waiting.or(row.at_rest).map_or(0, |u| u.processes),
    )
}

pub fn format_heading() -> String {
    let memory = if cfg!(target_os = "macos") { "physical footprint" } else { "memory share (PSS)" };
    format!(
        "Each cell: {memory}, threads. All agents are held in the same moment.\n{:<20} {:>6} {:>7} {:>7} {:>13} {:>13} {:>13} {:>13} {:>13} {:>5}\n",
        "", "agents", "at once", "tokens", "at rest", "big outputs", "waiting", "answering", "finished", "procs"
    )
}

/// What one more agent costs while it waits, for each program: from the smallest to the largest
/// number of agents.
pub fn format_costs(report: &ManyReport) -> String {
    let mut who: Vec<&str> = report.rows.iter().filter(|r| r.reached > 0).map(|r| r.who.as_str()).collect();
    who.dedup();
    who.sort_unstable();
    who.dedup();
    let mut out = String::new();
    for name in who {
        let Some(most) = report.rows.iter().filter(|r| r.who == name && r.waiting.is_some()).max_by_key(|r| r.reached) else { continue };
        let base = most.at_rest.or_else(|| {
            report.rows.iter().find(|r| r.who == name && r.agents == 0).and_then(|r| r.waiting)
        });
        let (Some(base), Some(waiting)) = (base, most.waiting) else { continue };
        let each = |then: u64, now: u64| (now as f64 - then as f64) / most.reached as f64;
        out.push_str(&format!(
            "{name}: each of {} waiting agents adds {:.1} MB and {:.1} threads.\n",
            most.reached, each(base.memory, waiting.memory) / 1_000_000.0, each(base.threads, waiting.threads),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cost_of_one_agent_leaves_out_what_the_program_needs_anyway() {
        let used = |memory, threads| Some(Use { memory, resident: memory, threads, processes: 1 });
        let mut eva = ManyRow::new("Eva, helpers".into(), 8);
        (eva.reached, eva.at_rest, eva.waiting) = (8, used(20_000_000, 20), used(52_000_000, 36));
        let mut other = ManyRow::new("other".into(), 0);
        other.waiting = used(100_000_000, 10);
        let mut many = ManyRow::new("other".into(), 4);
        (many.reached, many.waiting) = (4, used(180_000_000, 14));
        let report = ManyReport { system: "linux".into(), tokens: 1, rows: vec![eva, other, many] };
        assert_eq!(format_costs(&report), "Eva, helpers: each of 8 waiting agents adds 4.0 MB and 2.0 threads.\nother: each of 4 waiting agents adds 20.0 MB and 1.0 threads.\n");
    }

    #[test]
    fn eva_reads_the_settings_of_a_measurement() {
        let table: toml::Table = settings(4555, "http://127.0.0.1:9/v1").parse().unwrap();
        assert_eq!(table["lanes"][0]["base_url"].as_str(), Some("http://127.0.0.1:9/v1"));
        assert_eq!(table["models"]["tier1_vertex_adc"]["enabled"].as_bool(), Some(false));
    }
}

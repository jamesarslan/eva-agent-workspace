//! Pure Rust `wb` (Workbench CLI v1.0.0) — Multi-Harness Software Factory, RAM Admission Guard,
//! Interruptive Explain-Loop Engine, Detached `--bg` Runner, Security Scanner & 60 FPS Mission Control TUI.

mod checked_reply;
mod detect;
mod engine;
mod harnesses;
mod launch;
mod lessons;
mod live;
mod notify;
mod policy;
#[forbid(unsafe_code)]
mod proof_stage;
mod prove;
mod registry_db;
mod safety;
mod security;
mod skills;
mod state;
mod swarm;
mod system;
mod text_apply;
mod trust;
mod ui;
mod vault;
mod watcher;

/// Prints what a person decides about, with every sign written out that a terminal would hide or
/// obey: plans, commands and findings come from a model.
macro_rules! show {
    ($($text:tt)*) => { println!("{}", eva_approvals::visible(&format!($($text)*))) };
}

/// Suppress spawning a console or Windows Terminal window for background subprocesses on Windows.
pub(crate) fn hide_console_window(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Build a subprocess `Command` with console-window creation suppressed on Windows.
pub(crate) fn background_command<S: AsRef<std::ffi::OsStr>>(program: S) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    hide_console_window(&mut cmd);
    cmd
}

/// Process exit code for a foreground `wb run` summary: 0 when the run finished as planned or
/// paused for the person's review, 1 when it failed, was stopped, or was held back (blocked).
fn run_exit_code(status: &str) -> i32 {
    match status {
        "completed" | "merged" | "awaiting_approval" | "needs_input" => 0,
        "failed" | "stopped" | "blocked" => 1,
        _ => 1,
    }
}

use std::env;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::{CrosstermBackend, TestBackend};
use ratatui::style::Color;
use ratatui::Terminal;
use serde::Serialize;
use serde_json::json;

use engine::{
    build_run_preview, check_policy_allows_profile, cleanup_run_negtest_worktrees, describe_memory_banner,
    preflight_policy, preflight_route, resume_run, resume_run_with_opts, run_batch, run_factory,
    spawn_detached_self, terminate_pid, validate_batch_graph, BatchTaskItem, CheckpointData, ResumeOpts,
    RunConfig, RunPreview,
};
use harnesses::probe_all_clis;
use prove::run_simultaneous_prove;
use registry_db::RegistryDb;
use security::load_patterns_file;
use state::{default_db_path, find_proof_path, App, VERSION};
use system::{probe_loopback_endpoints, snapshot_memory};
use ui::draw_ui;
use vault::{load_openrouter_key, save_secret};

#[derive(Parser, Debug)]
#[command(
    name = "wb",
    version = VERSION,
    about = "Workbench CLI — Pure Rust Multi-Harness Software Factory, RAM Guard & 60 FPS Mission Control TUI"
)]
struct Cli {
    /// Launch TUI directly in interactive 4-harness demo mode (compat with `wb-ui --demo`)
    #[arg(long)]
    demo: bool,

    /// Skip the boot splash animation
    #[arg(long)]
    no_splash: bool,

    /// Quick health check (compat with `wb-ui --check`)
    #[arg(long)]
    check: bool,

    /// Run fast Trojan-Unicode + secret scan on PATH (compat with `wb-ui --scan PATH`)
    #[arg(long, value_name = "PATH")]
    scan: Option<PathBuf>,

    /// Dump a single headless rendered frame as JSON (tab index)
    #[arg(long, value_name = "TAB")]
    dump_frame: Option<usize>,

    /// Headless frame width (used with --dump-frame)
    #[arg(long, default_value_t = 140)]
    width: u16,

    /// Headless frame height (used with --dump-frame)
    #[arg(long, default_value_t = 38)]
    height: u16,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Guided interactive wizard: auto-detects folder, available harnesses & local LLMs, asks task or file path, and launches the factory
    #[command(visible_aliases = ["start", "init", "wizard"])]
    New {
        /// Optional starting folder (defaults to current working directory)
        #[arg(short, long)]
        repo: Option<PathBuf>,
    },

    /// Show sessions waiting for your answer/input + their reasoning, and pick one to inspect actions taken & reply
    #[command(visible_aliases = ["waiting", "review"])]
    Inbox {
        /// Emit machine-readable JSON of all waiting sessions + reasoning previews
        #[arg(long)]
        json: bool,
    },

    /// Open the interactive 60 FPS Mission Control TUI (aliases: top, live)
    #[command(visible_aliases = ["top", "live"])]
    Watch {
        #[arg(long)]
        demo: bool,
        #[arg(long)]
        no_splash: bool,
    },

    /// Launch a worktree-isolated SDLC, Explain-Loop, or direct task run (supports detached `--bg`)
    Run {
        /// Task description or Slack feedback to execute
        task: String,

        /// Target git repository or workspace path
        #[arg(short, long, default_value = ".")]
        repo: PathBuf,

        /// Workflow: sdlc | explain-loop | direct
        #[arg(short, long, default_value = "sdlc")]
        workflow: String,

        /// Worker profile. Use omp-preset:NAME for one saved preset. Auto tries omp-claude, claude-cli, pi and agy-cli in order. With agy-only it uses agy-cli.
        #[arg(short, long, default_value = "auto")]
        profile: String,

        /// Optional harness profile override for planning (SPEC / EXPLAIN / CRITIC); defaults to `--profile`
        #[arg(long = "plan-profile")]
        plan_profile: Option<String>,

        /// Optional harness profile override for independent reviewers (REVIEW); defaults to `--profile`
        #[arg(long = "review-profile")]
        review_profile: Option<String>,

        /// Autonomy mode: hands-on (pauses for approval) | default | dark (fully autonomous)
        #[arg(short, long, default_value = "default")]
        mode: String,

        /// Data policy: default | strict-client-local-only | agy-only (agy-only: every stage runs through the Antigravity CLI `agy`, nothing else, no fallback; stored on the run so resume/retry/switch/reply keep it)
        #[arg(long, default_value = "default")]
        policy: String,

        /// Safety level: safe | balanced | turbo. safe plans first and waits, holds workers to file edits plus the project's checks, and refuses workers that cannot be held to that; balanced (default) keeps the usual worker permissions and stops for approval at risky commands or protected files; turbo has no built-in stop. Eva passes the computer's level here.
        #[arg(long, default_value = "balanced")]
        safety: String,

        /// Optional architecture markdown file to attach as context
        #[arg(long)]
        arch: Option<String>,

        /// Optional explicit model override passed to the harness
        #[arg(long, default_value = "")]
        model: String,

        /// How hard the model works: low, medium, high, xhigh or max. For Claude Code, Antigravity and FreeHand profiles
        #[arg(long, default_value = "")]
        effort: String,

        /// Optional OpenAI-compatible local LLM base URL (e.g. http://127.0.0.1:8081/v1)
        #[arg(long, default_value = "")]
        local_url: String,

        /// Optional custom CLAUDE_CONFIG_DIR for customer-isolated Claude Code sessions
        #[arg(long, default_value = "")]
        claude_config_dir: String,

        /// System RAM Admission Guard minimum free RAM in GB (blocks/waits before launch to prevent OOM)
        #[arg(long, default_value_t = 2.0)]
        min_free_ram_gb: f64,

        /// Shell command invoked on interruptive/terminal states (receives WB_RUN_ID, WB_STATUS, WB_MESSAGE)
        #[arg(long)]
        notify_cmd: Option<String>,

        /// Per-stage idle timeout in seconds (active streaming builds extend up to 4x; default: 1800s)
        #[arg(long, default_value_t = 1800)]
        timeout: u64,

        /// Optional verification shell command run after build (fails loop back into builder when --max-loops > 1)
        #[arg(long)]
        verify_cmd: Option<String>,

        /// Maximum autonomous build->verify->fix loop passes (default: 1; set e.g. 3 for self-healing release loops)
        #[arg(long, default_value_t = 1)]
        max_loops: u32,
        /// Review the plan before building and revise it if the critic finds issues.
        #[arg(long)]
        critic: bool,

        /// Maximum plan critic revision loops (default: 2)
        #[arg(long, default_value_t = 2)]
        critic_loops: u32,

        /// Run three read-only reviewers (security, code quality, architecture) after checks pass.
        #[arg(long)]
        reviewers: bool,

        /// Treat an unreadable critic or reviewer answer (no verdict) as a blocking failure
        #[arg(long)]
        strict_review: bool,

        /// Run changed test files on the base commit and require them to fail before the fix.
        #[arg(long)]
        negative_test: bool,

        /// Extra filename or path pattern to treat as a test file for --negative-test (repeatable)
        #[arg(long = "test-pattern")]
        test_patterns: Vec<String>,

        /// Keep isolated git worktree on disk after completion
        #[arg(long)]
        keep_worktree: bool,

        /// Merge the run branch into the repository's currently checked-out branch after passing gates.
        #[arg(long)]
        merge: bool,

        /// Merge the run branch into this branch via a temporary worktree without touching the repository's current checkout.
        #[arg(long = "merge-into")]
        merge_into: Option<String>,

        /// Allow --merge-into to target the repository's main branch.
        #[arg(long)]
        allow_main: bool,

        /// Stop for approval (or block in dark mode) if the run touches a matching path, and always run checks against the base commit's copy.
        #[arg(long = "protect")]
        protect: Vec<String>,

        /// Load extra --protect path patterns, one per line, from a file.
        #[arg(long = "protect-file")]
        protect_file: Option<PathBuf>,

        /// Stop the run if a harness step runs a matching command (visible for omp, pi, agy stream-json, and replay; not visible for claude, codex, agy json, or HTTP profiles).
        #[arg(long = "forbid-command")]
        forbid_command: Vec<String>,

        /// Load extra --forbid-command patterns, one per line, from a file.
        #[arg(long = "forbid-command-file")]
        forbid_command_file: Option<PathBuf>,

        /// Override repository project policy file (defaults to <repo>/.workbench-cli/policy.toml when present).
        #[arg(long = "policy-file")]
        policy_file: Option<PathBuf>,

        /// Stop for approval (or block in dark mode) if total changed lines exceed N.
        #[arg(long = "max-changed-lines")]
        max_changed_lines: Option<usize>,

        /// Stop for approval (or block in dark mode) if total changed files exceed N.
        #[arg(long = "max-changed-files")]
        max_changed_files: Option<usize>,

        /// Block the run without committing or merging if no verification check ran.
        #[arg(long = "require-check")]
        require_check: bool,
        /// Skip injecting prior repo lessons into the run prompt
        #[arg(long = "no-lessons")]
        no_lessons: bool,
        /// Inject a curated coding skill into the run prompt (repeatable; see `wb skills list`)
        #[arg(long = "skill")]
        skills: Vec<String>,
        /// Run the proof-checking stage after checks (binds command outputs, diff scope, runtime artifacts, and independent verdict to candidate_sha)
        #[arg(long = "proof-verify")]
        proof_verify: bool,
        /// Require runtime/browser proof artifacts; marks status `unproven` (amber) instead of `verified` when missing or unreachable
        #[arg(long = "proof-require-artifacts")]
        proof_require_artifacts: bool,
        /// Local loopback URL to capture headless Chromium screenshot/console proof when CDP is reachable (repeatable)
        #[arg(long = "proof-url")]
        proof_urls: Vec<String>,
        /// Invoke Eva's independent fresh-context verifier (`/api/evidence/check`) over `<EVA_HOME>/run/eva.sock` (never sends author transcript)
        #[arg(long = "proof-fresh-verifier")]
        proof_fresh_verifier: bool,
        /// Path pattern that must not be modified without human approval during proof verification (repeatable)
        #[arg(long = "proof-protected")]
        proof_protected: Vec<String>,
        /// Print everything this run would load (rules, policy, checks, lessons, RAM guard) and exit without running
        #[arg(long)]
        preview: bool,
        /// Detach immediately and run in background (replaces manual tmux sessions)
        #[arg(long)]
        bg: bool,

        /// Emit machine-readable JSON output (ideal for Hermes / Telegram / CI automation)
        #[arg(long)]
        json: bool,
    },

    /// Resume a paused, failed, stopped, or completed checkpoint (`awaiting_approval` / `needs_input` / `failed` / `stopped` / `completed`)
    ///
    /// With no other option it takes one more kind of run: a `blocked` run that stopped only because its planning step ran a
    /// risky command (not at the Safe level) goes back to the plan pause, where you can reply or approve; nothing is started.
    /// A reply never continues a run that a safety check stopped or holds for approval.
    Resume {
        /// Run ID or unique suffix
        id: String,

        /// Approve plan and execute build + verification gates
        #[arg(long)]
        approve: bool,

        /// Reject plan and clean up isolated worktree
        #[arg(long)]
        reject: bool,

        /// Provide feedback to iterate another explain-loop pass (or combine with --approve)
        #[arg(long)]
        reply: Option<String>,

        /// Optional harness profile override (e.g. `--profile omp-claude`)
        #[arg(short, long)]
        profile: Option<String>,

        /// Optional idle timeout override in seconds (e.g. `--timeout 3600`)
        #[arg(long)]
        timeout: Option<u64>,

        /// Optional verification shell command for the build gate
        #[arg(long)]
        verify_cmd: Option<String>,

        /// Maximum autonomous build->verify->fix loop passes
        #[arg(long)]
        max_loops: Option<u32>,

        /// Only check a held-back run's finished work again and deliver it; refuse, changing
        /// nothing, when the run is not held back with finished work (no build is ever started)
        #[arg(long)]
        recheck: bool,

        /// Run the resumed execution detached in background (returns immediately)
        #[arg(long)]
        bg: bool,

        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// Execute a parallel batch JSON file with RAM Admission Guard
    Batch {
        /// Path to JSON array of tasks
        file: PathBuf,

        /// Target repository path
        #[arg(short, long, default_value = ".")]
        repo: PathBuf,

        /// Number of parallel worker threads
        #[arg(short, long, default_value_t = 2)]
        workers: usize,

        /// Default harness profile for batch items without one
        #[arg(short, long, default_value = "pi")]
        profile: String,

        /// Default workflow: sdlc | explain-loop | direct
        #[arg(long, default_value = "sdlc")]
        workflow: String,

        /// Default autonomy mode
        #[arg(long, default_value = "dark")]
        mode: String,

        /// Safety level for every run: safe | balanced | turbo (see `wb run --help`)
        #[arg(long, default_value = "balanced")]
        safety: String,

        /// Minimum free system RAM in GB before admitting each parallel worker
        #[arg(long, default_value_t = 2.0)]
        min_free_ram_gb: f64,

        /// Per-stage timeout in seconds (default: 1800s / 30 min)
        #[arg(long, default_value_t = 1800)]
        timeout: u64,
        /// Review the plan before building and revise it if the critic finds issues.
        #[arg(long)]
        critic: bool,

        /// Maximum plan critic revision loops (default: 2)
        #[arg(long, default_value_t = 2)]
        critic_loops: u32,

        /// Run three read-only reviewers (security, code quality, architecture) after checks pass.
        #[arg(long)]
        reviewers: bool,

        /// Treat an unreadable critic or reviewer answer (no verdict) as a blocking failure
        #[arg(long)]
        strict_review: bool,

        /// Run changed test files on the base commit and require them to fail before the fix.
        #[arg(long)]
        negative_test: bool,

        /// Extra filename or path pattern to treat as a test file for --negative-test (repeatable)
        #[arg(long = "test-pattern")]
        test_patterns: Vec<String>,

        /// Merge each run branch into this branch via a temporary worktree without touching the repository's current checkout.
        #[arg(long = "merge-into")]
        merge_into: Option<String>,

        /// Allow --merge-into to target the repository's main branch.
        #[arg(long)]
        allow_main: bool,

        /// Stop for approval (or block in dark mode) if a run touches a matching path, and always run checks against the base commit's copy.
        #[arg(long = "protect")]
        protect: Vec<String>,

        /// Load extra --protect path patterns, one per line, from a file.
        #[arg(long = "protect-file")]
        protect_file: Option<PathBuf>,

        /// Stop a run if a harness step runs a matching command (visible for omp, pi, agy stream-json, and replay; not visible for claude, codex, agy json, or HTTP profiles).
        #[arg(long = "forbid-command")]
        forbid_command: Vec<String>,

        /// Load extra --forbid-command patterns, one per line, from a file.
        #[arg(long = "forbid-command-file")]
        forbid_command_file: Option<PathBuf>,

        /// Stop for approval (or block in dark mode) if total changed lines exceed N.
        #[arg(long = "max-changed-lines")]
        max_changed_lines: Option<usize>,

        /// Stop for approval (or block in dark mode) if total changed files exceed N.
        #[arg(long = "max-changed-files")]
        max_changed_files: Option<usize>,

        /// Block a run without committing or merging if no verification check ran.
        #[arg(long = "require-check")]
        require_check: bool,
        /// Exit unsuccessfully for an empty batch or any unfinished or unsuccessful task.
        #[arg(long)]
        require_success: bool,

        /// Force offline replay profile for dry-run verification
        #[arg(long)]
        replay: bool,

        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// List factory instances with quick numbers (`wb ls`, `wb list -w` for waiting answers)
    #[command(visible_aliases = ["ls"])]
    List {
        #[arg(short, long, default_value_t = 25)]
        limit: usize,

        /// Show only instances waiting for your answer / approval
        #[arg(short = 'w', long)]
        awaiting: bool,

        /// Show only active (running + awaiting) instances
        #[arg(short = 'a', long)]
        active: bool,

        /// Show archived instances
        #[arg(long)]
        archived: bool,

        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// Interactively attach to a waiting or running instance to view its plan, reply, approve, or reject
    #[command(visible_aliases = ["a", "open", "continue"])]
    Attach {
        /// Instance number from `wb list` (e.g. `1`), run ID, or short suffix (e.g. `79cf`). Omit to auto-pick waiting instance.
        target: Option<String>,
    },

    /// Shortcut: approve a waiting, failed, or completed instance (detaches to bg by default; pass `--fg` to wait)
    Approve {
        /// Instance number from `wb list`, run ID, or suffix
        target: String,

        /// Optional harness profile override (e.g. `--profile omp-claude`)
        #[arg(short, long)]
        profile: Option<String>,

        /// Optional idle timeout override in seconds (e.g. `--timeout 3600`)
        #[arg(long)]
        timeout: Option<u64>,

        /// Optional verification shell command for autonomous verify-and-loop
        #[arg(long)]
        verify_cmd: Option<String>,

        /// Maximum autonomous build->verify->fix loop passes
        #[arg(long)]
        max_loops: Option<u32>,

        /// Optional extra instructions passed along with approval (flag form)
        #[arg(long)]
        note: Option<String>,

        /// Run approved build detached in background (default; kept for flag compatibility)
        #[arg(long)]
        bg: bool,

        /// Wait in foreground until build finishes instead of detaching
        #[arg(long)]
        fg: bool,

        #[arg(long)]
        json: bool,

        /// Optional extra comment/instructions after the target (quotes optional!)
        #[arg(trailing_var_arg = true)]
        comment: Vec<String>,
    },

    /// Live-switch a running, paused, or failed instance to another harness profile (e.g. `wb switch 1 omp-claude`)
    #[command(visible_aliases = ["swap"])]
    Switch {
        /// Instance number from `wb list`, run ID, or suffix
        target: String,

        /// Target harness profile (e.g. omp-claude, claude-cli, omp-pareto)
        profile: String,

        /// Optional idle timeout override in seconds
        #[arg(long)]
        timeout: Option<u64>,

        /// Optional continuation note passed to the resumed worker
        #[arg(trailing_var_arg = true)]
        note: Vec<String>,
    },

    /// Shortcut: reject & clean up a waiting instance by list number or ID/suffix
    Reject {
        /// Instance number from `wb list`, run ID, or suffix
        target: String,

        #[arg(long)]
        json: bool,
    },

    /// Shortcut: retry a failed/stopped run from scratch (detaches to bg by default; pass `--fg` to wait)
    Retry {
        /// Instance number from `wb list`, run ID, or suffix
        target: String,

        /// Optional new harness profile (e.g. omp-gemini, omp-claude, omp-codex, omp-pareto)
        #[arg(short, long)]
        profile: Option<String>,

        /// Optional timeout override in seconds (default: 1800s / 30 min)
        #[arg(long, default_value_t = 1800)]
        timeout: u64,

        /// Launch retry detached in background (default; kept for flag compatibility)
        #[arg(long)]
        bg: bool,

        /// Wait in foreground until retry finishes instead of detaching
        #[arg(long)]
        fg: bool,
    },

    /// Reply to a waiting run or send a follow-up to a finished run (background by default).
    /// A reply to a completed, merged or stopped run can start work immediately.
    /// Queued, running and paused runs cannot take a reply. Without a revision, the run is
    /// checked from the moment this command selects it. Supply the revision to protect an earlier review.
    ///
    /// A reply alone never approves a safety finding: a run that a safety check stopped or holds is not started by it.
    Reply {
        /// Instance number from `wb list`, run ID, or suffix
        target: String,

        /// Execute the follow-up immediately (like approve + comment) instead of pausing in read-only explain-loop
        #[arg(short = 'x', long)]
        execute: bool,

        /// Run detached in background (default; kept for flag compatibility)
        #[arg(long)]
        bg: bool,

        /// Wait in foreground until agent replies instead of detaching
        #[arg(long)]
        fg: bool,

        #[arg(long)]
        json: bool,

        /// Accept only the reviewed request. Use the full run ID and reply_revision from `wb status ID --json`.
        /// Background acceptance confirms receipt only. Exit 3 means the run changed or cannot take a reply. Exit 4 means
        /// receipt is uncertain. Check the run before replying again.
        #[arg(long, group = "reply_version")]
        expected_reply_revision: Option<String>,

        #[arg(long, hide = true, requires_all = ["reply_version", "fg"], conflicts_with_all = ["bg", "json"])]
        report_claim: bool,

        #[arg(long, hide = true, group = "reply_version", requires = "report_claim")]
        follow_up_revision: Option<String>,

        /// Feedback or follow-up message (quotes optional!)
        #[arg(trailing_var_arg = true, required = true)]
        feedback: Vec<String>,
    },

    /// List instances, or inspect a specific instance by number/ID (`wb status 2`)
    Status {
        /// Optional instance number (`1`, `2`) or ID/suffix to inspect directly
        target: Option<String>,

        #[arg(short, long, default_value_t = 30)]
        limit: usize,

        /// Filter: all | active | awaiting | finished | archived
        #[arg(short, long, default_value = "all")]
        filter: String,

        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// Inspect live event stream & saved plan preview for a run ID
    Logs {
        /// Run ID or suffix
        id: String,

        #[arg(short, long, default_value_t = 40)]
        limit: usize,

        #[arg(long)]
        json: bool,
    },

    /// Mark a running or paused instance as stopped
    Stop {
        /// Run ID or suffix
        id: String,
    },

    /// Archive (or restore) a finished run in history
    Archive {
        /// Run ID or suffix
        id: String,

        /// Restore an archived run back to completed
        #[arg(long)]
        restore: bool,
    },

    /// Run simultaneous multi-harness SWE engineering proof across live harnesses
    Prove {
        /// Harness profiles to race simultaneously
        #[arg(long, num_args = 1.., default_values = ["claude-cli", "claude-openrouter", "agy-cli", "pi-openrouter"])]
        configs: Vec<String>,

        /// Minimum free RAM (GB) enforced before each cell
        #[arg(long, default_value_t = 2.0)]
        min_free_ram_gb: f64,

        /// Write the comparison but exit unsuccessfully unless every case was solved.
        #[arg(long)]
        require_solved: bool,

        /// Harness timeout in seconds. Each test suite also has a separate limit of up to 30 seconds.
        #[arg(long, default_value_t = 240)]
        timeout: u64,

        /// Output directory for JSON proof report
        #[arg(long, default_value = "proofs")]
        out_dir: PathBuf,
    },

    /// Auto-discover local OpenAI-compatible LLM endpoints across 14 loopback ports
    Models {
        #[arg(long)]
        json: bool,
    },

    /// Probe installed agent harness CLIs (claude, agy, pi, omp, codex, hermes, git)
    Harnesses {
        #[arg(long)]
        json: bool,
    },

    /// Full hardware, RAM Guard, GPU VRAM, CLI, vault, local LLM & effective route preflight check
    Doctor {
        /// Routing profile to check, e.g. auto, omp-preset:studio, omp-gemini or agy-cli
        #[arg(short = 'p', long, default_value = "auto")]
        profile: String,

        /// Optional explicit model override to test in route preflight
        #[arg(long, default_value = "")]
        model: String,

        /// Preview read-only route instead of writable builder route
        #[arg(long)]
        read_only: bool,

        /// Data policy to evaluate in route preflight (default | strict-client-local-only | agy-only)
        #[arg(long, default_value = "default")]
        policy: String,

        #[arg(long)]
        json: bool,
    },

    /// Native Rust Trojan-Source BiDi Unicode & leaked secret scanner
    Scan {
        #[arg(default_value = ".")]
        path: PathBuf,

        #[arg(long)]
        json: bool,
    },

    /// Read normalized durable event envelopes from SQLite (`wb events --json` for external watchers/plugins)
    Events {
        /// Optional run ID or suffix filter
        #[arg(long)]
        run: Option<String>,

        /// Return events with SQLite row_id strictly greater than this cursor
        #[arg(long, default_value_t = 0)]
        since: i64,

        /// Maximum events per fetch
        #[arg(long, default_value_t = 100)]
        limit: usize,

        /// Only these kinds (comma-separated, e.g. `step` or `run_completed,gate_failed`).
        /// Without it, live `step` events (one per tool-call intent) are left out.
        #[arg(long, value_delimiter = ',')]
        kind: Vec<String>,

        /// Return the newest `--limit` matching events (still printed oldest first)
        #[arg(long)]
        newest: bool,

        /// Stream new events continuously as NDJSON lines until Ctrl-C
        #[arg(long)]
        follow: bool,

        #[arg(long)]
        json: bool,
    },

    /// Read-only event watcher with persisted cursor, dedupe outbox & stale-approval suppression.
    ///
    /// Digest classes emitted in plain and `--json` output:
    ///   pending_approval  Run paused waiting for operator approval or input (`approval_needed`).
    ///   terminal_failure  Run ended as failed; at most one item per failed run (`run_failed` / `gate_failed`).
    ///                     Retryable check passes emit `gate_retry` and `info`, which are progress and make no notice.
    ///   blocked           Run held back by guardrails, a missing/timed-out check, or commit/merge (`run_blocked` / `gate_blocked`).
    ///   stall_detected    Running instance had no update past `--stall-secs`.
    WatchEvents {
        /// Persistent watcher cursor/outbox namespace
        #[arg(long, default_value = "default")]
        watcher_id: String,

        /// Run a single poll pass and exit (ideal for cron, plugins, or CI)
        #[arg(long)]
        once: bool,

        /// Dry-run mode: record digest in outbox without dispatching external transports
        #[arg(long, default_value_t = true)]
        dry_run: bool,

        /// Flag running instances silent longer than this threshold (seconds; 0 disables)
        #[arg(long, default_value_t = 900)]
        stall_secs: u64,

        /// Poll interval in seconds when not using `--once`
        #[arg(long, default_value_t = 10)]
        interval: u64,

        #[arg(long)]
        json: bool,
    },

    /// Bounded 2-Builder + Independent Verifier Micro-DAG Swarm (`wb swarm run|template|status`)
    Swarm {
        #[command(subcommand)]
        action: SwarmAction,
    },

    /// Configure and test native TLS SMTP / Gmail email trigger hooks (`wb notify setup|status|test|disable`)
    Notify {
        #[command(subcommand)]
        action: NotifyAction,
    },

    /// Store an API key securely in owner-only ~/.workbench-cli/secrets.json (0600 on Unix)
    Auth {
        /// Provider name (e.g. openrouter)
        provider: String,

        /// API key value (if omitted, reads from OPENROUTER_API_KEY env var)
        #[arg(long)]
        key: Option<String>,
    },

    /// Inspect or clear the Lesson & Friction Ledger (`wb lessons list|clear`)
    Lessons {
        #[command(subcommand)]
        action: LessonsAction,
    },

    /// List or inspect bundled curated coding-run skills (`wb skills list|show`)
    Skills {
        #[command(subcommand)]
        action: SkillsAction,
    },

    /// Manage per-folder trust records (`wb trust list|add|remove`)
    Trust {
        #[command(subcommand)]
        action: TrustAction,
    },

    /// Launch an external coding agent in a trusted folder with a chosen model and plugin handoff
    Launch {
        /// Target repository or workspace folder
        #[arg(short, long, default_value = ".")]
        repo: PathBuf,

        /// Coding agent worker profile, e.g. omp-preset:studio, claude-cli, codex, pi or agy-cli
        #[arg(short, long)]
        profile: String,

        /// Optional model override passed to the coding agent
        #[arg(long)]
        model: Option<String>,

        /// Plugin or MCP server id to hand off to the coding agent (repeatable)
        #[arg(long = "plugin")]
        plugins: Vec<String>,

        /// Record trust for the folder if it is not already trusted
        #[arg(long)]
        trust: bool,

        /// Print the resolved launch command, model, trust status, and plugin handoff plan without spawning
        #[arg(long = "dry-run")]
        dry_run: bool,

        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// Show or change the order of the models the running Eva uses (like `eva lanes order`)
    Order(WbOrderArgs),

    /// Show or change who does the work for Eva's new runs, and Eva's first pick (like `eva route`)
    Route {
        #[command(flatten)]
        args: eva_control::RouteArgs,

        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },
}

/// `wb order [<name>...] [--reset]`, `wb order use|skip|unskip <name>`: the running Eva's model
/// order, the same as `eva lanes order|use|skip|unskip` (shared code in `eva-control`).
#[derive(clap::Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
struct WbOrderArgs {
    #[command(subcommand)]
    action: Option<eva_control::OrderAction>,

    #[command(flatten)]
    order: eva_control::OrderArgs,

    /// Emit machine-readable JSON output
    #[arg(long, global = true)]
    json: bool,
}

/// Runs one `wb order` / `wb route` command against the Eva of `EVA_HOME` (or `~/.eva-runtime`) and
/// exits with its code (2 when no Eva is running).
fn run_eva_control(json: bool, f: impl FnOnce(&eva_control::LocalEva, &mut eva_control::Io<'_>) -> io::Result<u8>) -> ! {
    use std::io::Write;
    let eva = eva_control::LocalEva::new(eva_control::LocalEva::default_data_dir());
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut err = io::stderr();
    let code = f(&eva, &mut eva_control::Io { out: &mut out, err: &mut err, json }).unwrap_or(1);
    let _ = out.flush();
    std::process::exit(i32::from(code));
}

#[derive(Subcommand, Debug)]
enum LessonsAction {
    /// List recorded lessons (optionally scoped to a repository)
    List {
        /// Filter lessons to this repository path
        #[arg(short, long)]
        repo: Option<PathBuf>,

        /// Emit machine-readable JSON array
        #[arg(long)]
        json: bool,
    },
    /// Clear recorded lessons (all, or only for `--repo`)
    Clear {
        /// Clear lessons only for this repository path
        #[arg(short, long)]
        repo: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
enum SkillsAction {
    /// List all bundled curated coding-run skills
    List {
        /// Emit machine-readable JSON array
        #[arg(long)]
        json: bool,
    },
    /// Show full guidance for one curated skill
    Show {
        /// Skill name (e.g. bug-fix, add-tests, security-audit, refactor-safe, docs-sync)
        name: String,
        /// Emit machine-readable JSON object
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum TrustAction {
    /// List all trusted folders
    List {
        /// Emit machine-readable JSON array
        #[arg(long)]
        json: bool,
    },
    /// Record trust for a folder
    Add {
        /// Folder path to trust
        path: PathBuf,
        /// Optional human note stored with the trust record
        #[arg(long)]
        note: Option<String>,
        /// Emit machine-readable JSON object
        #[arg(long)]
        json: bool,
    },
    /// Revoke trust for a folder
    Remove {
        /// Folder path to revoke
        path: PathBuf,
        /// Emit machine-readable JSON object
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum SwarmAction {
    /// Print a starter 2-builder + verifier swarm manifest JSON template
    Template,

    /// Execute a bounded micro-DAG swarm from a JSON manifest (rejects overlapping ownership pre-launch)
    Run {
        /// Path to SwarmManifest JSON file
        manifest: PathBuf,

        /// Target git repository path
        #[arg(short = 'r', long, default_value = ".")]
        repo: PathBuf,

        #[arg(long)]
        json: bool,
    },

    /// Inspect typed SQLite board events for a swarm ID or suffix
    Status {
        swarm_id: String,

        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum NotifyAction {
    /// Save SMTP / Gmail trigger hook configuration to ~/.workbench-cli/notify.json
    Setup {
        /// Sender email address (e.g. your Gmail address)
        #[arg(long)]
        from: String,

        /// Recipient email address for questions / explain-loop checkpoints / completions
        #[arg(long)]
        to: String,

        /// Path to plain-text SMTP App Password file (whitespace stripped automatically)
        #[arg(long, default_value = "")]
        password_file: String,

        /// Optional App Password to store in owner-only ~/.workbench-cli/secrets.json instead of a file path
        #[arg(long)]
        password: Option<String>,

        /// SMTP server hostname
        #[arg(long, default_value = "smtp.gmail.com")]
        smtp_host: String,

        /// SMTPS TLS port (465 for Gmail SMTPS)
        #[arg(long, default_value_t = 465)]
        smtp_port: u16,

        /// Subject prefix
        #[arg(long, default_value = "[wb]")]
        prefix: String,
    },

    /// Show current email notification hook configuration
    Status,

    /// Send a live test trigger email using the configured SMTP / Gmail hook
    Test {
        #[arg(long, default_value = "Workbench CLI Trigger Hook Test")]
        subject: String,

        #[arg(long, default_value = "Live test from Pure Rust Workbench CLI (`wb notify test`). Interruptive explain-loop questions and completions will trigger emails like this.")]
        message: String,
    },

    /// Send a consolidated Work Report email summarizing all running and awaiting-input instances
    Digest {
        #[arg(long, default_value = "Work Report — Sessions Running & Awaiting Your Answers")]
        subject: String,
    },

    /// Poll Gmail IMAP once for email replies from the configured recipient (`to_email`) and trigger approve/reply/reject
    Poll,

    /// Continuously watch Gmail IMAP for email replies and automatically resume waiting instances (use `--bg` to daemonize)
    Listen {
        /// Polling interval in seconds
        #[arg(long, default_value_t = 20)]
        interval: u64,

        /// Detach and run the IMAP reply listener in the background
        #[arg(long)]
        bg: bool,
    },

    /// Disable email trigger hooks
    Disable,
}

#[derive(Serialize)]
struct DumpCell {
    s: String,
    fg: [u8; 3],
    bg: [u8; 3],
    b: bool,
}

#[derive(Serialize)]
struct DumpFrame {
    width: u16,
    height: u16,
    rows: Vec<Vec<DumpCell>>,
}

fn color_to_rgb(c: Color, is_bg: bool) -> [u8; 3] {
    match c {
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Black => [12, 16, 22],
        Color::White => [235, 240, 246],
        Color::Gray => [170, 180, 192],
        Color::DarkGray => [102, 114, 128],
        Color::Cyan | Color::LightCyan => [108, 212, 212],
        Color::Green | Color::LightGreen => [104, 206, 144],
        Color::Yellow | Color::LightYellow => [236, 196, 108],
        Color::Red | Color::LightRed => [235, 114, 114],
        Color::Blue | Color::LightBlue => [102, 160, 240],
        Color::Magenta | Color::LightMagenta => [198, 132, 232],
        _ => {
            if is_bg {
                [12, 16, 22]
            } else {
                [222, 228, 236]
            }
        }
    }
}

fn dump_headless_frame(tab: usize, demo: bool, width: u16, height: u16) -> io::Result<()> {
    let mut app = App::new(default_db_path(), find_proof_path(), true);
    app.tab = tab;
    if demo {
        app.demo_mode = true;
        app.tick = 60;
        app.populate_demo();
    }
    let backend = TestBackend::new(width, height);
    // The in-memory screen cannot fail: its error type has no values.
    let Ok(mut terminal) = Terminal::new(backend);
    let Ok(_) = terminal.draw(|f| draw_ui(f, &app));
    let buf = terminal.backend().buffer();
    let mut rows = Vec::with_capacity(height as usize);
    for y in 0..height {
        let mut row = Vec::with_capacity(width as usize);
        for x in 0..width {
            let cell = &buf[(x, y)];
            row.push(DumpCell {
                s: cell.symbol().to_string(),
                fg: color_to_rgb(cell.fg, false),
                bg: color_to_rgb(cell.bg, true),
                b: cell.modifier.contains(ratatui::style::Modifier::BOLD),
            });
        }
        rows.push(row);
    }
    let out = DumpFrame { width, height, rows };
    println!("{}", serde_json::to_string(&out).unwrap_or_default());
    Ok(())
}

fn run_tui(start_demo: bool, skip_splash: bool) -> io::Result<()> {
    let mut app = App::new(default_db_path(), find_proof_path(), skip_splash);
    if start_demo {
        app.demo_mode = true;
        app.populate_demo();
    }

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let tick_rate = Duration::from_millis(33);
    let mut last_tick = Instant::now();

    loop {
        terminal.draw(|f| draw_ui(f, &app))?;
        let timeout = tick_rate.saturating_sub(last_tick.elapsed());
        if event::poll(timeout)? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    if app.boot_frames > 0 {
                        app.boot_frames = 0;
                        continue;
                    }
                    match (key.code, key.modifiers) {
                        (KeyCode::Char('q'), _) | (KeyCode::Char('Q'), _) | (KeyCode::Esc, _) => break,
                        (KeyCode::Char('c'), KeyModifiers::CONTROL) => break,
                        (KeyCode::Tab, _) => app.tab = (app.tab + 1) % 5,
                        (KeyCode::BackTab, _) => app.tab = (app.tab + 4) % 5,
                        (KeyCode::Char('1'), _) => app.tab = 0,
                        (KeyCode::Char('2'), _) => app.tab = 1,
                        (KeyCode::Char('3'), _) => {
                            app.tab = 2;
                            app.reload_proof();
                        }
                        (KeyCode::Char('4'), _) => app.tab = 3,
                        (KeyCode::Char('5' | '?'), _) => app.tab = 4,
                        (KeyCode::Up, _) | (KeyCode::Char('k'), _) => {
                            if app.tab == 2 {
                                app.selected_proof_cell = app.selected_proof_cell.saturating_sub(1);
                            } else {
                                app.selected_instance = app.selected_instance.saturating_sub(1);
                            }
                        }
                        (KeyCode::Down, _) | (KeyCode::Char('j'), _) => {
                            if app.tab == 2 {
                                app.selected_proof_cell = app.selected_proof_cell.saturating_add(1);
                            } else {
                                app.selected_instance = app.selected_instance.saturating_add(1);
                            }
                        }
                        (KeyCode::Char('f'), _) | (KeyCode::Char('F'), _) | (KeyCode::Char(']'), _) => {
                            app.filter = app.filter.next();
                            app.selected_instance = 0;
                        }
                        (KeyCode::Char('['), _) => {
                            app.filter = app.filter.prev();
                            app.selected_instance = 0;
                        }
                        (KeyCode::Char('a'), _) | (KeyCode::Char('A'), _) => app.archive_selected(false),
                        (KeyCode::Char('u'), _) | (KeyCode::Char('U'), _) => app.archive_selected(true),
                        (KeyCode::Enter, _) => {
                            if app.tab == 0 && !app.visible_instances().is_empty() {
                                app.tab = 1;
                            }
                        }
                        (KeyCode::Char('d'), _) | (KeyCode::Char('D'), _) => {
                            app.demo_mode = !app.demo_mode;
                            app.status_note = if app.demo_mode {
                                "Example runs, not real ones".into()
                            } else {
                                String::new()
                            };
                            app.poll_db();
                        }
                        (KeyCode::Char('c'), _) | (KeyCode::Char('C'), _) => app.clear_finished(),
                        (KeyCode::Char('r'), _) | (KeyCode::Char('R'), _) => {
                            app.reload_proof();
                            app.poll_db();
                            app.mem = snapshot_memory();
                            app.status_note = "Refreshed".into();
                        }
                        _ => {}
                    }
                }
            }
        }
        if last_tick.elapsed() >= tick_rate {
            app.on_tick();
            last_tick = Instant::now();
        }
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    println!("Left wb. Runs in the background go on.");
    Ok(())
}

fn resolve_target_id(db: &RegistryDb, target: &str) -> Result<String, String> {
    resolve_target(db, target).map(|rec| rec.instance_id)
}

fn resolve_target(db: &RegistryDb, target: &str) -> Result<registry_db::InstanceRecord, String> {
    let trimmed = target.trim();
    if let Ok(idx) = trimmed.parse::<usize>() {
        if idx >= 1 && idx <= 50 {
            let rows: Vec<_> = db
                .list(50)?
                .into_iter()
                .filter(|r| r.status != "archived")
                .collect();
            if let Some(rec) = rows.into_iter().nth(idx - 1) {
                return Ok(rec);
            }
        }
    }
    if let Some(rec) = db.get(trimmed)? {
        return Ok(rec);
    }
    Err(format!("Instance `{trimmed}` not found. Run `wb list` to see IDs and numbers."))
}

fn short_suffix(id: &str) -> &str {
    if id.len() > 4 {
        &id[id.len() - 4..]
    } else {
        id
    }
}

/// One run as JSON for `--json` output: the stored record plus `can_recheck` (held back by the
/// last check with its finished work kept, so `wb resume <id> --approve` delivers without building).
fn instance_json(rec: &registry_db::InstanceRecord) -> serde_json::Value {
    let mut v = serde_json::to_value(rec).unwrap_or(serde_json::Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.insert("can_recheck".to_string(), json!(engine::can_recheck(rec)));
    }
    v
}

fn send_reply(target: &str, execute: bool, text: &str, detached: bool) -> Result<Option<engine::RunSummary>, String> {
    // Bind the first selection, including list numbers and suffixes. A second lookup could
    // see another question or turn a plain planning reply into a follow-up build.
    let rec = resolve_target(&RegistryDb::open_default()?, target)?;
    let id = &rec.instance_id;
    if let Some(why) = engine::guard_hold_refusal(&rec, execute) {
        return Err(why);
    }
    if matches!(rec.status.as_str(), "queued" | "running" | "paused") {
        return Err(checked_reply::NOT_WAITING.into());
    }
    let cp = serde_json::from_str::<CheckpointData>(&rec.checkpoint_json)
        .map_err(|_| format!("Run `{id}` does not have a resumable checkpoint"))?;
    if let Some(version) = checked_reply::revision(&rec, &cp) {
        return checked_reply::Request::new(version, false).send(id, execute, text, detached);
    }
    let version = checked_reply::follow_up(&rec, &cp).ok_or(checked_reply::CHANGED)?;
    let approve = execute || (!engine::held_by_safety_check(&rec) && matches!(rec.status.as_str(), "completed" | "merged" | "stopped"));
    checked_reply::Request::follow_up(version, false).send(id, approve, text, detached)
}

/// Says so where a plan that waits for a yes is shown only up to where the summary cuts it, after
/// 400 or 600 characters.
fn cut_note(summary: &engine::RunSummary) -> String {
    if !matches!(summary.plan_preview.chars().count(), 400 | 600) {
        return String::new();
    }
    format!("\n[This is only its start. `wb status {}` shows all of it.]", short_suffix(&summary.run_id))
}

fn print_reply(summary: &engine::RunSummary, as_json: bool) {
    if as_json {
        println!("{}", serde_json::to_string_pretty(summary).unwrap_or_default());
    } else {
        show!(
            "[{}] {} | Estimated cost {}\n\n--- Output ---\n{}{}\n\nContinue with `wb attach {}` or `wb approve {} --bg`.",
            summary.status.to_uppercase(),
            summary.run_id,
            run_cost_text(summary.cost_usd),
            summary.plan_preview,
            cut_note(summary),
            short_suffix(&summary.run_id),
            short_suffix(&summary.run_id),
        );
    }
}

// A zero registry value can mean that the worker supplied no price. Keep
// machine outputs numeric and label human summaries as estimates.
fn has_run_price(usd: f64) -> bool {
    usd.is_finite() && usd > 0.0
}

fn estimate_label(usd: f64) -> String {
    format!("Estimated cost {}", run_cost_text(usd))
}

fn run_cost_text(usd: f64) -> String {
    if !has_run_price(usd) {
        "unavailable".into()
    } else if usd < 0.0001 {
        "under $0.0001".into()
    } else {
        format!("${usd:.4}")
    }
}

fn print_numbered_list(db: &RegistryDb, filter: &str, limit: usize, as_json: bool) {
    let reconciled = db.reconcile_stale_running();
    // Archived runs come last in `list`, so a page of other runs is never filled with them.
    let rows = if filter.eq_ignore_ascii_case("archived") {
        db.list_archived(limit).unwrap_or_default()
    } else {
        db.list(limit).unwrap_or_default()
    };
    let filtered: Vec<_> = rows
        .into_iter()
        .filter(|r| match filter.to_lowercase().as_str() {
            "active" => matches!(
                r.status.as_str(),
                "running" | "awaiting_approval" | "needs_input" | "paused" | "queued"
            ),
            "awaiting" => matches!(r.status.as_str(), "awaiting_approval" | "needs_input"),
            "finished" => matches!(
                r.status.as_str(),
                "completed" | "merged" | "failed" | "rejected" | "stopped"
            ),
            "archived" => r.status == "archived",
            _ => r.status != "archived",
        })
        .collect();
    let mem = snapshot_memory();
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "version": VERSION,
                "reconciled_stale": reconciled,
                "system": mem,
                "instances": filtered.iter().map(instance_json).collect::<Vec<_>>(),
            }))
            .unwrap_or_default()
        );
        return;
    }

    println!("Workbench CLI v{VERSION} · {}", describe_memory_banner());
    if reconciled > 0 {
        println!("  (auto-reconciled {reconciled} stale worker process(es) whose PID exited)");
    }
    if filtered.is_empty() {
        println!("No instances matching filter `{filter}`.");
        return;
    }
    println!(
        "{:<4} {:<24} {:<9} {:<17} {:<5} {:<13} {}",
        "#", "ID", "HARNESS", "STATUS", "PCT", "EST. COST", "REPO & TASK"
    );
    let mut awaiting_count = 0usize;
    for (i, r) in filtered.iter().enumerate() {
        if matches!(r.status.as_str(), "awaiting_approval" | "needs_input") {
            awaiting_count += 1;
        }
        let status_tag = match r.status.as_str() {
            "awaiting_approval" => "? AWAIT ANSWER",
            "needs_input" => "? NEEDS INPUT",
            "running" => "* RUNNING",
            "completed" => "✓ COMPLETED",
            "merged" => "✓ MERGED",
            "failed" => "x FAILED",
            "stopped" => "! STOPPED",
            "rejected" => "- REJECTED",
            other => other,
        };
        let snippet: String = r.task.chars().take(54).collect();
        println!(
            "{:<4} {:<24} {:<9} {:<17} {:>3}%  {:<13} [{}] {}",
            format!("[{}]", i + 1),
            r.instance_id,
            r.harness,
            status_tag,
            r.progress_pct,
            run_cost_text(r.cost_usd),
            r.repo,
            snippet
        );
        if r.status == "running" && !r.bubble.is_empty() {
            println!("     └─ {}", r.bubble.chars().take(100).collect::<String>());
        }
    }
    if awaiting_count > 0 {
        println!(
            "\n{} instance(s) waiting for your answer -> run `wb attach` (or `wb attach 1`, `wb approve 1`, `wb reply 1 \"...\"`).",
            awaiting_count
        );
    }
}

fn interactive_attach(target: Option<String>) -> Result<(), String> {
    use std::io::{BufRead, Write};

    let db = RegistryDb::open_default()?;
    let _ = db.reconcile_stale_running();

    let mut run_id = if let Some(t) = target {
        resolve_target_id(&db, &t)?
    } else {
        let all: Vec<_> = db
            .list(30)?
            .into_iter()
            .filter(|r| r.status != "archived")
            .collect();
        let waiting: Vec<_> = all
            .iter()
            .filter(|r| matches!(r.status.as_str(), "awaiting_approval" | "needs_input"))
            .collect();
        if waiting.len() == 1 {
            waiting[0].instance_id.clone()
        } else if waiting.len() > 1 {
            println!("Multiple instances are waiting for your answer:");
            for (i, r) in waiting.iter().enumerate() {
                show!(
                    "  [{}] {} ({}) [{}] — {}",
                    i + 1,
                    r.instance_id,
                    r.harness,
                    r.repo,
                    r.task.chars().take(64).collect::<String>()
                );
            }
            print!("Pick number to attach (or 'q' to quit): ");
            let _ = io::stdout().flush();
            let mut choice = String::new();
            io::stdin()
                .lock()
                .read_line(&mut choice)
                .map_err(|e| format!("stdin read failed: {e}"))?;
            let c = choice.trim();
            if c.is_empty() || c.eq_ignore_ascii_case("q") {
                return Ok(());
            }
            let idx: usize = c.parse().map_err(|_| format!("Invalid choice `{c}`"))?;
            waiting
                .get(idx.saturating_sub(1))
                .ok_or_else(|| format!("Choice #{idx} out of range"))?
                .instance_id
                .clone()
        } else {
            let running: Vec<_> = all.iter().filter(|r| r.status == "running").collect();
            if let Some(r) = running.first() {
                r.instance_id.clone()
            } else {
                return Err(
                    "No waiting or running instances to attach to. Run `wb list` to view recent runs."
                        .into(),
                );
            }
        }
    };

    loop {
        let _ = db.reconcile_stale_running();
        let rec = db
            .get(&run_id)?
            .ok_or_else(|| format!("Instance `{run_id}` no longer exists"))?;
        run_id = rec.instance_id.clone();

        if rec.status == "running" {
            show!(
                "Attached to RUNNING {} ({}, [{}]) — live tailing (Ctrl+C to detach without stopping)...",
                rec.instance_id, rec.harness, rec.repo
            );
            let mut last_ev_id: i64 = 0;
            loop {
                let events = db.list_events_for(&run_id, 50).unwrap_or_default();
                for ev in events {
                    if ev.id > last_ev_id {
                        show!("  ▸ {}", ev.message);
                        last_ev_id = ev.id;
                    }
                }
                let _ = db.reconcile_stale_running();
                let cur = db.get(&run_id)?.ok_or("instance vanished")?;
                if cur.status != "running" {
                    println!("\nInstance transitioned -> {}", cur.status.to_uppercase());
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            continue;
        }

        println!("\n================================================================");
        show!(
            "  {}  |  {}  |  {}  |  [{}]  |  Estimated cost {}",
            rec.instance_id,
            rec.harness,
            rec.status.to_uppercase(),
            rec.repo,
            run_cost_text(rec.cost_usd)
        );
        if !rec.branch.is_empty() {
            show!("  Branch: {}", rec.branch);
        }
        let tokens = |n: i64| if n > 0 { n.to_string() } else { "unavailable".into() };
        show!(
            "  Tokens: {} in / {} out  |  Stage: {} ({}%)",
            tokens(rec.prompt_tokens), tokens(rec.completion_tokens), rec.stage_label, rec.progress_pct
        );
        show!("  Task  : {}", rec.task);
        println!("================================================================");

        let events = db.list_events_for(&run_id, 14).unwrap_or_default();
        if !events.is_empty() {
            println!("\n--- Summary of Actions Taken ---");
            for ev in &events {
                show!("  ▸ {}", ev.message);
            }
        }

        let cp_opt = serde_json::from_str::<CheckpointData>(&rec.checkpoint_json).ok();
        if let Some(cp) = &cp_opt {
            if let Some(c) = &cp.critic_report {
                show!("  Plan Risk : {} (critic verdict: {}, model: {})", c.risk, c.verdict, c.model);
                if !c.findings.is_empty() {
                    println!("  Critic Findings:");
                    for f in &c.findings {
                        show!("    - {f}");
                    }
                }
            }
            if !cp.plan_text.is_empty() {
                show!(
                    "\n--- Agent Reasoning & Proposed Plan (Iteration #{}) ---\n{}\n",
                    cp.iteration, cp.plan_text
                );
            }
            if !cp.guard_findings.is_empty() {
                println!("  Safety findings:");
                for f in &cp.guard_findings {
                    show!("    - [{}] {}", f.kind, f.detail);
                }
            }
        }
        let safety_next = engine::guard_next_step(&rec);
        if let Some(next) = &safety_next {
            show!("  Safety: {next}");
        }

        let is_waiting = matches!(rec.status.as_str(), "awaiting_approval" | "needs_input");
        if !is_waiting && engine::held_by_safety_check(&rec) {
            // A run that a safety check stopped is not followed up from here: typed text would
            // be taken as an approval. The line above says what can be done with it.
            println!("----------------------------------------------------------------");
            println!("  Nothing was started. Detached from `{}`.", short_suffix(&run_id));
            return Ok(());
        }
        let has_checkpoint = !rec.checkpoint_json.trim().is_empty();
        if !is_waiting && !has_checkpoint {
            println!("Instance is `{}` and has no resumable context. Run `wb retry {} --bg` to start fresh.", rec.status, short_suffix(&run_id));
            return Ok(());
        }

        println!("----------------------------------------------------------------");
        if is_waiting {
            println!("  [y / approve] build & verify  |  [y <comment>] approve with note  |  [n / reject] cancel  |  [q] detach");
            println!("  Or type feedback directly to iterate the explain-loop:");
        } else {
            println!("  Session is `{}` — you can still follow up with full prior context!", rec.status);
            println!("  [y <instruction>] execute follow-up now (in bg)  |  [q] exit");
            println!("  Or type a follow-up question / instruction directly:");
        }
        print!("wb ({})> ", short_suffix(&run_id));
        let _ = io::stdout().flush();

        let mut line = String::new();
        let n = io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| format!("stdin read failed: {e}"))?;
        if n == 0 {
            println!("\nDetached (instance `{run_id}` remains saved).");
            return Ok(());
        }
        let input = line.trim();
        if input.is_empty() {
            continue;
        }
        let low = input.to_lowercase();
        if matches!(low.as_str(), "q" | "quit" | "exit" | "detach") {
            println!("Detached. Re-attach anytime with `wb attach {}`.", short_suffix(&run_id));
            return Ok(());
        }
        if matches!(low.as_str(), "n" | "no" | "reject" | "cancel") {
            let done = resume_run(&run_id, false, true, None)?;
            show!("[{}] {} — {}", done.status.to_uppercase(), done.run_id, done.summary);
            return Ok(());
        }
        let approve_with_note: Option<Option<String>> = if matches!(low.as_str(), "y" | "yes" | "approve" | "approved" | "ok" | "go") {
            Some(None)
        } else if low.starts_with("y ") || low.starts_with("yes ") || low.starts_with("approve ") || low.starts_with("approved ") || low.starts_with("go ") {
            let rest = input
                .split_once(' ')
                .map(|(_, r)| r.trim().trim_start_matches(':').trim().to_string())
                .filter(|s| !s.is_empty());
            Some(rest)
        } else {
            None
        };

        if let Some(note_opt) = approve_with_note {
            if rec.profile_id == "replay" {
                println!("Approving `{run_id}` and executing build + verification gates...");
                let done = resume_run(&run_id, true, false, note_opt.as_deref())?;
                show!(
                    "\n[{}] {} | branch={} | diff_sha={} | Estimated cost {} | {:.1}s\n  {}",
                    done.status.to_uppercase(),
                    done.run_id,
                    done.branch,
                    done.diff_sha,
                    run_cost_text(done.cost_usd),
                    done.duration_s,
                    done.summary
                );
            } else {
                let mut fwd = vec!["resume".into(), run_id.clone(), "--approve".into()];
                if let Some(ref note_txt) = note_opt {
                    fwd.push("--reply".into());
                    fwd.push(note_txt.clone());
                }
                let pid = spawn_detached_self(&fwd)?;
                show!(
                    "\n✓ Approved `{run_id}`! Executing in background (pid={pid}).\n  Watch live in `wb` or wait for completion email; run `wb inbox` for other sessions."
                );
            }
            return Ok(());
        }

        if !is_waiting {
            // Follow-up on a completed run: execute immediately in background with the user's instruction
            let fwd = vec![
                "resume".into(),
                run_id.clone(),
                "--approve".into(),
                "--reply".into(),
                input.to_string(),
            ];
            let pid = spawn_detached_self(&fwd)?;
            show!(
                "\n✓ Follow-up launched on `{run_id}` in background (pid={pid}).\n  Watch live in `wb` or wait for the HTML email answer."
            );
            return Ok(());
        }

        println!("Sending feedback to `{run_id}` for next explain-loop iteration...");
        let _rev = resume_run(&run_id, false, false, Some(input))?;
        // Loop back to print the revised plan and prompt again!
    }
}

fn prompt_line(prompt: &str) -> Result<String, String> {
    use std::io::{BufRead, Write};
    print!("{prompt}");
    let _ = io::stdout().flush();
    let mut s = String::new();
    let n = io::stdin()
        .lock()
        .read_line(&mut s)
        .map_err(|e| format!("stdin read failed: {e}"))?;
    if n == 0 {
        return Err("EOF on stdin".into());
    }
    Ok(s.trim().to_string())
}

fn resolve_task_input(raw: &str, repo: &std::path::Path) -> Result<(String, Option<PathBuf>), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Task or requirement file path cannot be empty.".into());
    }
    let candidate_str = trimmed.strip_prefix('@').unwrap_or(trimmed).trim_matches('"').trim_matches('\'');
    let p = PathBuf::from(candidate_str);
    let resolved = if p.is_file() {
        Some(p)
    } else {
        let joined = repo.join(candidate_str);
        if joined.is_file() {
            Some(joined)
        } else {
            None
        }
    };
    if let Some(file_path) = resolved {
        let body = fs::read_to_string(&file_path)
            .map_err(|e| format!("Failed reading requirement file {}: {e}", file_path.display()))?;
        let trimmed_body = body.trim();
        if trimmed_body.is_empty() {
            return Err(format!("Requirement file {} is empty.", file_path.display()));
        }
        let header = format!(
            "Implement requirements from {}:\n\n{}",
            file_path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| candidate_str.into()),
            trimmed_body.chars().take(6000).collect::<String>()
        );
        return Ok((header, Some(file_path)));
    }
    Ok((trimmed.to_string(), None))
}

fn detect_git_branch(repo: &std::path::Path) -> Option<String> {
    let out = background_command("git")
        .args(["-C", &repo.to_string_lossy(), "rev-parse", "--abbrev-ref", "HEAD"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let b = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if b.is_empty() { None } else { Some(b) }
}

fn run_interactive_wizard(initial_repo: Option<PathBuf>) -> Result<(), String> {
    let mem = snapshot_memory();
    let default_ram_guard = if mem.total_ram_gb <= 34.0 { 2.0 } else { 3.5 };
    let cwd = initial_repo.unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    println!("\n================================================================");
    println!("  Workbench CLI v{VERSION} — Interactive Software Factory Wizard");
    println!("  Hardware: {}", describe_memory_banner());
    println!("================================================================\n");

    // Step 1: Workspace / Repository folder
    let git_hint = detect_git_branch(&cwd)
        .map(|b| format!(" (git branch: {b})"))
        .unwrap_or_else(|| " (workspace dir)".into());
    println!("1) Target folder / repository:");
    println!("   Current: {}{git_hint}", cwd.display());
    let repo_in = prompt_line("   Folder path [Enter = current]: ")?;
    let repo = if repo_in.is_empty() {
        cwd
    } else {
        let p = PathBuf::from(repo_in.trim_matches('"').trim_matches('\''));
        if p.is_absolute() { p } else { cwd.join(p) }
    };
    if !repo.exists() {
        return Err(format!("Folder does not exist: {}", repo.display()));
    }

    // Step 2: Auto-detect available harnesses & local LLMs
    println!("\n2) Probing available harnesses & local LLMs on this machine...");
    let clis = probe_all_clis();
    let has_cli = |id: &str| clis.iter().any(|c| c.id == id && c.available);
    let has_or = load_openrouter_key().is_some();
    let eps = probe_loopback_endpoints();

    // (profile_id, label, local_url, model_override)
    let mut choices: Vec<(String, String, String, String)> = Vec::new();
    if has_cli("omp") {
        choices.push(("omp-claude".into(), "Oh-My-Pi -> Anthropic Claude (auto-failover -> Codex -> Gemini Vertex)".into(), String::new(), String::new()));
        choices.push(("omp-codex".into(), "Oh-My-Pi -> OpenAI Codex (`openai-codex`, auto-failover -> Gemini -> Claude)".into(), String::new(), String::new()));
        choices.push(("omp-gemini".into(), "Oh-My-Pi -> Google Vertex Gemini (`gemini-vertex`, auto-failover -> Antigravity CLI -> Codex -> Claude)".into(), String::new(), String::new()));
        choices.push(("omp".into(), "Oh-My-Pi (use this computer’s defaults and approvals)".into(), String::new(), String::new()));
        if has_or {
            choices.push(("omp-pareto".into(), "Oh-My-Pi -> OpenRouter `openrouter/auto-code` (paid API fallback)".into(), String::new(), String::new()));
            choices.push(("omp-ergo".into(), "Oh-My-Pi -> OpenRouter `amazon/ergo-1.0` (paid API + Hydrogen tools)".into(), String::new(), String::new()));
        }
    }
    if has_cli("claude") {
        choices.push(("claude-cli".into(), "Claude Code CLI (configured account)".into(), String::new(), String::new()));
    }
    if has_cli("pi") {
        choices.push(("pi".into(), "Pi CLI (default provider + migrated MCPs & skills)".into(), String::new(), String::new()));
    }
    if has_cli("pi") && has_or {
        choices.push(("pi-pareto".into(), "Pi CLI -> OpenRouter `openrouter/auto-code` (paid API Pareto router, medium)".into(), String::new(), String::new()));
        choices.push(("pi-pareto-small".into(), "Pi CLI -> OpenRouter `openrouter/auto-code` (paid API, small / low thinking)".into(), String::new(), String::new()));
        choices.push(("pi-pareto-high".into(), "Pi CLI -> OpenRouter `openrouter/auto-code` (paid API, high reasoning tier)".into(), String::new(), String::new()));
        choices.push(("pi-openrouter".into(), "Pi CLI -> OpenRouter DeepSeek V4.1 Flash (API billing)".into(), String::new(), String::new()));
    }
    if has_cli("claude") && has_or {
        choices.push(("claude-pareto".into(), "Claude Code -> OpenRouter `openrouter/auto-code` (paid API Pareto router)".into(), String::new(), String::new()));
        choices.push(("claude-openrouter".into(), "Claude Code -> OpenRouter DeepSeek V4.1 Flash".into(), String::new(), String::new()));
    }
    if has_cli("agy") {
        choices.push(("agy-cli".into(), "Google Antigravity CLI (`agy`)".into(), String::new(), String::new()));
    }
    if has_cli("codex") {
        choices.push(("codex-cli".into(), "OpenAI Codex CLI (`codex exec --full-auto`)".into(), String::new(), String::new()));
    }
    if has_cli("freehand") {
        choices.push(("freehand".into(), "Microsoft FreeHand (configured default)".into(), String::new(), String::new()));
        choices.push(("freehand-claude".into(), "Microsoft FreeHand -> Anthropic (`--provider anthropic`)".into(), String::new(), String::new()));
        choices.push(("freehand-copilot".into(), "Microsoft FreeHand -> GitHub Copilot (`--provider copilot`)".into(), String::new(), String::new()));
        for ep in &eps {
            let mdl = ep.models.first().cloned().unwrap_or_else(|| "local-model".into());
            choices.push((
                "freehand-local".into(),
                format!("Microsoft FreeHand (Local OpenAI-compatible: {mdl} @ {})", ep.url),
                ep.url.clone(),
                mdl,
            ));
        }
    }
    for ep in &eps {
        let mdl = ep.models.first().cloned().unwrap_or_else(|| "local-model".into());
        choices.push((
            "local-api".into(),
            format!("Local LLM HTTP: {mdl} @ {}", ep.url),
            ep.url.clone(),
            mdl,
        ));
    }
    if has_or {
        choices.push(("openrouter".into(), "Direct OpenRouter HTTP (DeepSeek V4.1 Flash)".into(), String::new(), String::new()));
    }
    if has_cli("claude") || has_cli("agy") || !eps.is_empty() {
        choices.push(("dream-team".into(), "Dream-Team Hybrid (local critic + frontier builder)".into(), String::new(), String::new()));
    }
    choices.push(("replay".into(), "Offline Replay (zero-LLM instant dry-run)".into(), String::new(), String::new()));

    for (i, (pid, label, _, _)) in choices.iter().enumerate() {
        println!("   [{}] {:<18} {}", i + 1, pid, label);
    }
    println!("   Check charges and plan coverage with your provider, including any fallback routes.");
    let h_in = prompt_line("   Choose harness [Enter = 1]: ")?;
    let h_idx: usize = if h_in.is_empty() {
        0
    } else {
        h_in.parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .filter(|&i| i < choices.len())
            .ok_or_else(|| format!("Invalid harness choice `{h_in}`"))?
    };
    let (profile, _, local_url, model_override) = choices[h_idx].clone();

    // Step 3: Workflow
    println!("\n3) Workflow:");
    println!("   [1] explain-loop  (Recommended: plans read-only first -> review reasoning in `wb inbox` -> approve/reply)");
    println!("   [2] sdlc          (Full autonomous plan -> build -> test -> Rust security scan in isolated worktree)");
    println!("   [3] direct        (Fast single-pass execution)");
    let wf_in = prompt_line("   Choose workflow [Enter = 1]: ")?;
    let (workflow, mode) = match wf_in.as_str() {
        "" | "1" | "explain-loop" => ("explain-loop".to_string(), "default".to_string()),
        "2" | "sdlc" => ("sdlc".to_string(), "dark".to_string()),
        "3" | "direct" => ("direct".to_string(), "dark".to_string()),
        other => return Err(format!("Invalid workflow choice `{other}`")),
    };

    // Step 4: Task / Requirement / File Path
    println!("\n4) Task, Slack feedback, or requirement file path (e.g. `@requirements.md` or `docs/spec.md`):");
    let raw_task = prompt_line("   Task or file path: ")?;
    let (task, loaded_file) = resolve_task_input(&raw_task, &repo)?;
    if let Some(ref f) = loaded_file {
        println!("   Loaded requirements from: {}", f.display());
    }

    // Step 5: Optional architecture/context file auto-detection
    let auto_arch = ["ARCHITECTURE.md", "AGENTS.md", "REPOSITORIES.md", "DEVELOPMENT.md"]
        .iter()
        .map(|name| repo.join(name))
        .find(|p| p.is_file());
    let arch_file = if let Some(ref ap) = auto_arch {
        let name = ap.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let a_in = prompt_line(&format!(
            "\n5) Context/architecture file detected (`{name}`). Attach it? [Enter = yes, 'n' = skip, or type path]: "
        ))?;
        match a_in.to_lowercase().as_str() {
            "" | "y" | "yes" => Some(ap.to_string_lossy().to_string()),
            "n" | "no" | "skip" => None,
            _ => Some(a_in.trim_matches('"').to_string()),
        }
    } else {
        let a_in = prompt_line("\n5) Optional architecture/spec file path [Enter = none]: ")?;
        if a_in.is_empty() { None } else { Some(a_in.trim_matches('"').to_string()) }
    };

    // Step 6: Detached background vs Foreground
    println!("\n6) Launch mode:");
    println!("   [1] Detached background (--bg)  (Recommended: frees terminal; review waiting runs in `wb inbox` or `wb`)");
    println!("   [2] Foreground                  (Run here and open interactive approval prompt immediately)");
    let bg_in = prompt_line("   Choose mode [Enter = 1]: ")?;
    let run_bg = !matches!(bg_in.as_str(), "2" | "fg" | "foreground");

    println!(
        "\nStarting factory: repo={} | harness={} | workflow={} | RAM guard>={:.1}GB | mode={}",
        repo.display(),
        profile,
        workflow,
        default_ram_guard,
        if run_bg { "detached --bg" } else { "foreground" }
    );

    if run_bg {
        let mut fwd: Vec<String> = vec![
            "run".into(),
            task,
            "--repo".into(),
            repo.to_string_lossy().to_string(),
            "--workflow".into(),
            workflow,
            "--profile".into(),
            profile,
            "--mode".into(),
            mode,
            "--min-free-ram-gb".into(),
            default_ram_guard.to_string(),
            "--timeout".into(),
            "1800".into(),
        ];
        if let Some(ref a) = arch_file {
            fwd.push("--arch".into());
            fwd.push(a.clone());
        }
        if !model_override.is_empty() {
            fwd.push("--model".into());
            fwd.push(model_override);
        }
        if !local_url.is_empty() {
            fwd.push("--local-url".into());
            fwd.push(local_url);
        }
        let pid = spawn_detached_self(&fwd)?;
        println!("\n✓ Factory launched in background (pid={pid}).");
        println!("  Review waiting runs & reasoning : wb inbox");
        println!("  Watch live 60 FPS dashboard     : wb");
        println!("  List all runs                   : wb list");
        return Ok(());
    }

    let summary = run_factory(RunConfig {
        safety: Default::default(),
        task,
        repo_path: repo,
        workflow,
        profile,
        plan_profile: None,
        review_profile: None,
        mode,
        policy: "default".into(),
        policy_file: None,
        arch_file,
        model_override,
        effort: String::new(),
        local_url,
        claude_config_dir: String::new(),
        min_free_ram_gb: default_ram_guard,
        notify_cmd: None,
        keep_worktree: false,
        merge_on_approve: false,
        timeout_secs: 1800,
        verify_cmd: None,
        max_loops: 1,
        critic: env_flag_enabled("WB_CRITIC"),
        critic_loops: 2,
        reviewers: env_flag_enabled("WB_REVIEWERS"),
        strict_review: false,
        negative_test: env_flag_enabled("WB_NEGATIVE_TEST"),
        test_file_patterns: Vec::new(),
        protect_patterns: Vec::new(),
        forbid_command_patterns: Vec::new(),
        merge_into: None,
        allow_main: false,
        max_changed_lines: None,
        max_changed_files: None,
        require_check: false,
        no_lessons: false,
        skills: Vec::new(),
        proof_verify: false,
        proof_require_artifacts: false,
        proof_urls: Vec::new(),
        proof_fresh_verifier: false,
        proof_protected: Vec::new(),
    })?;

    if summary.status == "awaiting_approval" {
        return interactive_attach(Some(summary.run_id));
    }
    println!(
        "\n[{}] {} | branch={} | Estimated cost {} | {:.1}s\n  {}",
        summary.status.to_uppercase(),
        summary.run_id,
        summary.branch,
        run_cost_text(summary.cost_usd),
        summary.duration_s,
        summary.summary
    );
    Ok(())
}

fn run_inbox(as_json: bool) -> Result<(), String> {
    let db = RegistryDb::open_default()?;
    let reconciled = db.reconcile_stale_running();
    let rows = db.list(50)?;
    let waiting: Vec<_> = rows
        .into_iter()
        .filter(|r| matches!(r.status.as_str(), "awaiting_approval" | "needs_input"))
        .collect();

    if as_json {
        let items: Vec<_> = waiting
            .iter()
            .map(|r| {
                let cp = serde_json::from_str::<CheckpointData>(&r.checkpoint_json).ok();
                let events = db.list_events_for(&r.instance_id, 10).unwrap_or_default();
                json!({
                    "instance_id": r.instance_id,
                    "harness": r.harness,
                    "repo": r.repo,
                    "branch": r.branch,
                    "status": r.status,
                    "task": r.task,
                    "cost_usd": r.cost_usd,
                    "iteration": cp.as_ref().map(|c| c.iteration).unwrap_or(1),
                    "plan_risk": cp.as_ref().and_then(|c| c.critic_report.as_ref()).map(|cr| cr.risk.clone()),
                    "critic_report": cp.as_ref().and_then(|c| c.critic_report.clone()),
                    "reasoning_preview": cp.as_ref().map(|c| c.plan_text.chars().take(400).collect::<String>()).unwrap_or_default(),
                    "guard_findings": cp.as_ref().map(|c| c.guard_findings.clone()).unwrap_or_default(),
                    "safety_note": engine::guard_next_step(r),
                    "actions_taken": events.into_iter().map(|e| e.message).collect::<Vec<_>>(),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "waiting_count": items.len(),
                "reconciled_stale": reconciled,
                "sessions": items,
            }))
            .unwrap_or_default()
        );
        return Ok(());
    }

    println!("Workbench CLI v{VERSION} · Waiting Inbox ({} session(s) awaiting your input)", waiting.len());
    println!("Hardware: {}", describe_memory_banner());
    if reconciled > 0 {
        println!("  (auto-reconciled {reconciled} stale worker process(es))");
    }
    if waiting.is_empty() {
        println!("\nAll clear! No sessions are currently waiting for your command or approval.");
        println!("Start a new guided run with `wb new`, or view all runs with `wb list`.");
        return Ok(());
    }

    println!();
    for (i, r) in waiting.iter().enumerate() {
        let cp = serde_json::from_str::<CheckpointData>(&r.checkpoint_json).ok();
        let iter_n = cp.as_ref().map(|c| c.iteration).unwrap_or(1);
        let reasoning_snippet: String = cp
            .as_ref()
            .map(|c| {
                c.plan_text
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .take(2)
                    .collect::<Vec<_>>()
                    .join("  |  ")
            })
            .unwrap_or_else(|| r.bubble.clone())
            .chars()
            .take(140)
            .collect();
        let events = db.list_events_for(&r.instance_id, 6).unwrap_or_default();
        let last_action = events
            .last()
            .map(|e| e.message.as_str())
            .unwrap_or("Paused for review");

        show!(
            "  [{}] {}  ·  {}  ·  [{}]  ·  pass #{iter_n}  ·  Estimated cost {}",
            i + 1,
            r.instance_id,
            r.harness,
            r.repo,
            run_cost_text(r.cost_usd)
        );
        show!("      Task     : {}", r.task.chars().take(90).collect::<String>());
        if let Some(cr) = cp.as_ref().and_then(|c| c.critic_report.as_ref()) {
            show!("      Plan Risk: {} (critic: {})", cr.risk, cr.verdict);
        }
        show!("      Action   : {}", last_action.chars().take(95).collect::<String>());
        // The note for a plan pause names its commands itself; a finding after the build is
        // listed here.
        for f in cp.iter().filter(|c| c.awaiting_guard_approval).flat_map(|c| c.guard_findings.iter()) {
            show!("      Safety   : [{}] {}", f.kind, f.detail);
        }
        if let Some(next) = engine::guard_next_step(r) {
            show!("      Safety   : {next}");
        }
        show!("      Reasoning: {reasoning_snippet}");
        println!();
    }

    let choice = match prompt_line("Select session # to inspect full actions & answer (or Enter/q to exit): ") {
        Ok(c) => c,
        Err(_) => return Ok(()),
    };
    if choice.is_empty() || choice.eq_ignore_ascii_case("q") {
        return Ok(());
    }
    let idx: usize = choice
        .parse()
        .map_err(|_| format!("Invalid selection `{choice}`. Enter a number 1..={}.", waiting.len()))?;
    let selected = waiting
        .get(idx.saturating_sub(1))
        .ok_or_else(|| format!("Selection #{idx} out of range (1..={}).", waiting.len()))?;
    interactive_attach(Some(selected.instance_id.clone()))
}

fn process_inbound_email_replies() -> Result<usize, String> {
    let cfg = notify::load_notify_config()
        .ok_or("No notify config found. Run `wb notify setup` first.")?;
    if !cfg.enabled {
        return Ok(0);
    }
    let cmds = notify::poll_imap_replies(&cfg)?;
    if cmds.is_empty() {
        println!("[IMAP] No new email replies from {}.", cfg.to_email);
        return Ok(0);
    }
    let db = RegistryDb::open_default()?;
    let mut triggered = 0usize;
    for cmd in cmds {
        let Some(rec) = db.get(&cmd.run_id_hint)? else {
            println!("[IMAP] Ignoring reply UID {} — run `{}` not found.", cmd.uid, cmd.run_id_hint);
            continue;
        };
        if !matches!(rec.status.as_str(), "awaiting_approval" | "needs_input" | "stopped")
            || rec.checkpoint_json.trim().is_empty()
        {
            println!(
                "[IMAP] Skipping `{}` (status=`{}` is not awaiting input).",
                rec.instance_id, rec.status
            );
            continue;
        }
        match cmd.action {
            notify::MailAction::Approve { extra_notes } => {
                let mut fwd = vec!["resume".into(), rec.instance_id.clone(), "--approve".into()];
                if let Some(ref n) = extra_notes {
                    fwd.push("--reply".into());
                    fwd.push(n.clone());
                }
                let pid = spawn_detached_self(&fwd)?;
                let _ = db.append_event(
                    &rec.instance_id,
                    "green",
                    &format!("[MAIL REPLY] Approved via email from {} (pid={pid})", cfg.to_email),
                );
                println!(
                    "✓ [IMAP] Approved `{}` via email reply (`{}`) -> spawned bg pid={pid}",
                    rec.instance_id, cmd.subject
                );
                triggered += 1;
            }
            notify::MailAction::Reject => {
                let _ = resume_run(&rec.instance_id, false, true, None)?;
                let _ = db.append_event(
                    &rec.instance_id,
                    "red",
                    &format!("[MAIL REPLY] Rejected via email from {}", cfg.to_email),
                );
                println!("✓ [IMAP] Rejected `{}` via email reply.", rec.instance_id);
                triggered += 1;
            }
            notify::MailAction::Reply { feedback } => {
                // A mailed reply is never an approval of a safety finding.
                if let Some(why) = engine::guard_hold_refusal(&rec, false) {
                    println!("[IMAP] Skipping reply for `{}`: {why}", rec.instance_id);
                    continue;
                }
                let fwd = vec![
                    "resume".into(),
                    rec.instance_id.clone(),
                    "--reply".into(),
                    feedback.clone(),
                ];
                let pid = spawn_detached_self(&fwd)?;
                let _ = db.append_event(
                    &rec.instance_id,
                    "cyan",
                    &format!("[MAIL REPLY] Feedback received via email from {} (pid={pid})", cfg.to_email),
                );
                println!(
                    "✓ [IMAP] Iterating `{}` with email feedback -> spawned bg pid={pid}",
                    rec.instance_id
                );
                triggered += 1;
            }
        }
    }
    Ok(triggered)
}

#[inline(never)]
fn run_doctor_cmd(profile: &str, model: &str, read_only: bool, policy: &str, as_json: bool) -> bool {
    let mem = snapshot_memory();
    let clis = probe_all_clis();
    let eps = probe_loopback_endpoints();
    let has_or = load_openrouter_key().is_some();
    let route = harnesses::resolve_route(profile, model, read_only, policy);
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "version": VERSION,
                "engine": "pure-rust",
                "system": mem,
                "openrouter_key_configured": has_or,
                "harnesses": clis,
                "local_endpoints": eps,
                "route_preflight": route,
                "registry_db": default_db_path().to_string_lossy(),
            }))
            .unwrap_or_default()
        );
    } else {
        println!("Workbench CLI v{VERSION} (Pure Rust standalone binary)");
        println!("  System    : {}", describe_memory_banner());
        println!(
            "  OpenRouter: {}",
            if has_or {
                "CONFIGURED (vault / env)"
            } else {
                "NOT SET (run `wb auth openrouter --key ...`)"
            }
        );
        println!("  Registry  : {}", default_db_path().display());
        println!("  Harnesses :");
        for c in &clis {
            println!(
                "    {} {:<8} {}",
                if c.available { "✓" } else { "·" },
                c.id,
                if c.available { &c.path } else { "not found" }
            );
        }
        println!("  Local LLMs: {} detected", eps.len());
        for e in &eps {
            println!("    ✓ {} ({}) {:?}", e.url, e.kind, e.models);
        }
        println!("  Route Preflight ({}/{}):", route.host_os, route.host_arch);
        let policy_note = match route.policy.as_str() {
            "agy-only" if route.ready => " (enforced: only the Antigravity CLI `agy` may run; no fallback)",
            "agy-only" => " (enforced: this route is refused)",
            "strict-client-local-only" => " (enforced: local models only)",
            _ => "",
        };
        println!("    Policy   : {}{policy_note}", route.policy);
        println!(
            "    Status   : {} ({} -> {}, {} {})",
            if route.ready { "READY" } else { "BLOCKED" },
            route.requested_profile,
            route.effective_profile,
            route.harness,
            route.harness_version
        );
        println!(
            "    Model    : {} (requested: {}) | Mode: {} | Cap: {}",
            route.effective_model,
            if route.requested_model.is_empty() { "default" } else { &route.requested_model },
            route.approval_mode,
            route.tool_capability
        );
        if !route.available_presets.is_empty() {
            println!("    Presets  : {}", route.available_presets.join(", "));
        }
        if !route.fallback_chain.is_empty() {
            println!("    Chain    : {}", route.fallback_chain.join(" -> "));
        }
        println!("    Decision : {}", route.fallback_decision);
        if !route.resolved_argv.is_empty() {
            println!("    Argv     : {:?}", route.resolved_argv);
        }
        if let Some(ref reason) = route.blocking_reason {
            println!("    Blocked  : {reason}");
        }
    }
    route.ready
}

#[inline(never)]
fn run_events_cmd(run_filter: Option<&str>, mut since: i64, limit: usize, kinds: &[String], newest: bool, follow: bool, as_json: bool) {
    let Ok(db) = RegistryDb::open_default() else {
        eprintln!("Failed opening Workbench SQLite registry");
        std::process::exit(1);
    };
    let kinds: Vec<String> = kinds.iter().map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).collect();
    let filter = if kinds.is_empty() {
        registry_db::KindFilter::Except(vec!["step".into()])
    } else {
        registry_db::KindFilter::Only(kinds)
    };
    let mut newest = newest;
    loop {
        let fetched = db.list_envelopes_filtered(since, run_filter, limit, &filter, newest);
        // `--newest` picks the starting window; following then continues forward from it.
        newest = false;
        match fetched {
            Ok(evs) => {
                if as_json && !follow {
                    println!("{}", serde_json::to_string_pretty(&evs).unwrap_or_else(|_| "[]".into()));
                    return;
                }
                for ev in &evs {
                    if ev.row_id > since {
                        since = ev.row_id;
                    }
                    if as_json {
                        println!("{}", serde_json::to_string(ev).unwrap_or_default());
                    } else {
                        println!(
                            "#{} [{}] {} seq={} {}/{} — {}",
                            ev.row_id, ev.occurred_at, ev.run_id, ev.sequence, ev.stage, ev.kind, ev.reason
                        );
                    }
                }
                if !follow {
                    return;
                }
            }
            Err(e) => {
                eprintln!("Error reading events: {e}");
                std::process::exit(1);
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

#[inline(never)]
fn run_watch_events_cmd(
    watcher_id: &str,
    once: bool,
    dry_run: bool,
    stall_secs: u64,
    interval: u64,
    as_json: bool,
) {
    let Ok(db) = RegistryDb::open_default() else {
        eprintln!("Failed opening Workbench SQLite registry");
        std::process::exit(1);
    };
    let cfg = watcher::WatcherConfig {
        watcher_id: watcher_id.into(),
        stall_secs,
        dry_run,
    };
    loop {
        match watcher::poll_watcher_once(&db, &cfg) {
            Ok(rep) => {
                if as_json {
                    if once || !rep.digest.is_empty() {
                        println!("{}", serde_json::to_string_pretty(&rep).unwrap_or_default());
                    }
                } else if once || !rep.digest.is_empty() {
                    println!(
                        "Watcher `{}` (cursor {} -> {}, scanned={}, suppressed_hb={}, suppressed_stale={}, dupes={}): {} actionable",
                        rep.watcher_id,
                        rep.cursor_before,
                        rep.cursor_after,
                        rep.scanned_events,
                        rep.suppressed_heartbeats,
                        rep.suppressed_stale_approvals,
                        rep.suppressed_duplicates,
                        rep.digest.len()
                    );
                    for item in &rep.digest {
                        println!(
                            "  [{}] {} ({}) seq={} — {}",
                            item.category.to_uppercase(),
                            item.run_id,
                            item.repo,
                            item.sequence,
                            item.reason
                        );
                    }
                }
            }
            Err(e) => {
                eprintln!("Watcher poll error: {e}");
                if once {
                    std::process::exit(1);
                }
            }
        }
        if once {
            return;
        }
        std::thread::sleep(Duration::from_secs(interval.max(2)));
    }
}

#[inline(never)]
fn run_swarm_cmd(action: SwarmAction) {
    match action {
        SwarmAction::Template => {
            println!(
                "{}",
                serde_json::to_string_pretty(&swarm::sample_manifest()).unwrap_or_default()
            );
        }
        SwarmAction::Run {
            manifest,
            repo,
            json: as_json,
        } => {
            let txt = match fs::read_to_string(&manifest) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("Failed reading swarm manifest `{}`: {e}", manifest.display());
                    std::process::exit(1);
                }
            };
            let parsed: swarm::SwarmManifest = match serde_json::from_str(&txt) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("Invalid swarm manifest JSON: {e}");
                    std::process::exit(1);
                }
            };
            match swarm::run_bounded_swarm(&repo, parsed) {
                Ok(sum) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&sum).unwrap_or_default());
                    } else {
                        println!("{}", sum.summary);
                        if !sum.commit_sha.is_empty() {
                            println!("  Integration branch : {}", sum.integration_branch);
                            println!("  Commit SHA         : {}", sum.commit_sha);
                        }
                    }
                    if sum.status != "verified" {
                        std::process::exit(1);
                    }
                }
                Err(e) => {
                    eprintln!("Swarm rejected/failed: {e}");
                    std::process::exit(1);
                }
            }
        }
        SwarmAction::Status {
            swarm_id,
            json: as_json,
        } => {
            let Ok(db) = RegistryDb::open_default() else {
                eprintln!("Failed opening Workbench SQLite registry");
                std::process::exit(1);
            };
            match db.list_swarm_events(&swarm_id) {
                Ok(evs) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&evs).unwrap_or_else(|_| "[]".into()));
                    } else if evs.is_empty() {
                        println!("No swarm board events found for `{swarm_id}`.");
                    } else {
                        for e in evs {
                            println!(
                                "#{} [{}] ({}/{}) {} — {}",
                                e.id, e.occurred_at, e.swarm_id, e.worker_id, e.kind.to_uppercase(), e.summary
                            );
                        }
                    }
                }
                Err(e) => {
                    eprintln!("Failed querying swarm board: {e}");
                    std::process::exit(1);
                }
            }
        }
    }
}

fn run_scan_cmd(path: &PathBuf, as_json: bool) {
    let t0 = Instant::now();
    let (scanned, findings) = security::scan_directory(path);
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "scanned_files": scanned,
                "elapsed_ms": (ms * 10.0).round() / 10.0,
                "findings_count": findings.len(),
                "findings": findings.iter().map(|f| json!({
                    "kind": f.kind, "file": f.file, "line": f.line, "detail": f.detail
                })).collect::<Vec<_>>(),
            }))
            .unwrap_or_default()
        );
    } else {
        println!(
            "Rust security scan: {scanned} files in {ms:.1}ms | findings={}",
            findings.len()
        );
        for fnd in &findings {
            println!("  [{}] {}:{} — {}", fnd.kind, fnd.file, fnd.line, fnd.detail);
        }
    }
    if !findings.is_empty() {
        std::process::exit(1);
    }
}
fn env_flag_enabled(name: &str) -> bool {
    env::var(name)
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

fn print_optional_check_reports(cp: &CheckpointData) {
    if let Some(c) = &cp.critic_report {
        show!("Plan Risk: {} (critic={}, model={}, {:.2}s)", c.risk, c.verdict, c.model, c.elapsed_s);
        if !c.findings.is_empty() {
            for f in &c.findings {
                show!("  critic finding: {f}");
            }
        }
    }
    if let Some(nt) = &cp.negative_test_report {
        show!("Negative Test: {} ({:.2}s) — {}", nt.status, nt.elapsed_s, nt.summary);
    }
    if !cp.reviewer_reports.is_empty() {
        println!("Reviewers:");
        for r in &cp.reviewer_reports {
            show!(
                "  - {}: {} (severity={}, model={}, {:.2}s) — {}",
                r.lens, r.verdict, r.severity, r.model, r.elapsed_s, r.summary
            );
        }
    }
    if !cp.guard_findings.is_empty() {
        println!("Guard Findings:");
        for f in &cp.guard_findings {
            show!("  - [{}] {}", f.kind, f.detail);
        }
    }
}

fn main() {
    // Whether Eva (or one of its workers) started this wb, read before wb marks itself below:
    // `wb route` may then show the route but not change it.
    let started_by_eva = env::var_os(crate::safety::STARTED_BY_EVA_ENV).is_some_and(|v| !v.is_empty());
    // Every worker and check wb starts carries this mark; `eva level` and `eva setup` refuse to
    // raise Eva's safety level when they see it (see crates/wb/src/safety.rs).
    std::env::set_var(crate::safety::STARTED_BY_EVA_ENV, "1");
    let cli = Cli::parse();
    // Ordinary pipelines such as `wb list | head` should exit when the reader closes.
    // A reply worker must survive a lost receipt pipe once its claim has committed.
    #[cfg(unix)]
    if !matches!(&cli.command, Some(Commands::Reply { report_claim: true, .. })) {
        unsafe {
            extern "C" {
                fn signal(sig: i32, handler: usize) -> usize;
            }
            signal(13, 0); // SIGPIPE = 13, SIG_DFL = 0
        }
    }

fn print_run_preview(p: &RunPreview) {
    println!("Run preview (no worker started, no worktree created):");
    println!("  Repo           : {}", p.repo);
    println!("  Workflow / Mode: {} / {}", p.workflow, p.mode);
    println!("  Policy         : {}", p.policy);
    println!("  Safety level     : {}", p.safety);
    if !p.risky_command_rules.is_empty() {
        println!("  Stops at       : {}", p.risky_command_rules.join("; "));
    }
    if p.plan_profile == p.profile && p.review_profile == p.profile {
        println!("  Profile        : {}", p.profile);
    } else {
        println!(
            "  Profiles       : build={}, plan={}, review={}",
            p.profile, p.plan_profile, p.review_profile
        );
    }
    if p.rules_files.is_empty() {
        println!("  Rules files    : (none)");
    } else {
        println!("  Rules files    : {}", p.rules_files.join(", "));
    }
    println!(
        "  Policy file    : {}",
        p.project_policy.source.as_deref().unwrap_or("(none)")
    );
    if !p.project_policy.protected_paths.is_empty() {
        println!(
            "  Protected paths: {}",
            p.project_policy.protected_paths.join(", ")
        );
    }
    if !p.project_policy.forbidden_commands.is_empty() {
        println!(
            "  Forbidden cmds : {}",
            p.project_policy.forbidden_commands.join(", ")
        );
    }
    if p.project_policy.max_changed_files.is_some() || p.project_policy.max_changed_lines.is_some() {
        println!(
            "  Change limits  : max_files={}, max_lines={}",
            p.project_policy
                .max_changed_files
                .map(|n| n.to_string())
                .unwrap_or_else(|| "none".into()),
            p.project_policy
                .max_changed_lines
                .map(|n| n.to_string())
                .unwrap_or_else(|| "none".into())
        );
    }
    match &p.verify_cmd {
        Some(cmd) => println!("  Verify command : {} ({})", cmd, p.verify_cmd_source),
        None => println!("  Verify command : (none)"),
    }
    if p.lessons_disabled {
        println!("  Lessons        : (disabled via --no-lessons)");
    } else if p.lessons.is_empty() {
        println!("  Lessons        : (none matching this repo)");
    } else {
        println!("  Lessons        : {} matching", p.lessons.len());
        for l in &p.lessons {
            println!("    - [{}] {}: {}", l.category, l.summary, l.lesson);
        }
    }
    if p.skills.is_empty() {
        println!("  Skills         : (none)");
    } else {
        let names: Vec<&str> = p.skills.iter().map(|s| s.id.as_str()).collect();
        println!("  Skills         : {}", names.join(", "));
        for s in &p.skills {
            println!("    - {}: {}", s.id, s.summary);
        }
    }
    println!(
        "  RAM guard      : {} ({:.1}/{:.1} GB free, {:.0}% used, min {:.1} GB)",
        if p.ram_guard.ok { "OK" } else { "LOW" },
        p.ram_guard.available_ram_gb,
        p.ram_guard.total_ram_gb,
        p.ram_guard.used_pct,
        p.ram_guard.min_free_ram_gb
    );
}

    if cli.check {
        println!(
            "wb {VERSION} ready (Pure Rust | {} | db={})",
            describe_memory_banner(),
            default_db_path().display()
        );
        return;
    }
    if let Some(ref scan_path) = cli.scan {
        run_scan_cmd(scan_path, false);
        return;
    }
    if let Some(tab) = cli.dump_frame {
        if let Err(e) = dump_headless_frame(tab, cli.demo, cli.width, cli.height) {
            eprintln!("dump-frame error: {e}");
            std::process::exit(1);
        }
        return;
    }

    match cli.command {
        None => {
            if let Err(e) = run_tui(cli.demo, cli.no_splash) {
                eprintln!("TUI error: {e}");
                std::process::exit(1);
            }
        }
        Some(Commands::New { repo }) => {
            if let Err(e) = run_interactive_wizard(repo) {
                eprintln!("wb new: {e}");
                std::process::exit(1);
            }
        }
        Some(Commands::Inbox { json: as_json }) => {
            if let Err(e) = run_inbox(as_json) {
                eprintln!("wb inbox: {e}");
                std::process::exit(1);
            }
        }
        Some(Commands::Watch { demo, no_splash }) => {
            if let Err(e) = run_tui(demo || cli.demo, no_splash || cli.no_splash) {
                eprintln!("TUI error: {e}");
                std::process::exit(1);
            }
        }
        Some(Commands::Run {
            task,
            repo,
            workflow,
            profile,
            plan_profile,
            review_profile,
            mode,
            policy,
            safety,
            arch,
            model,
            effort,
            local_url,
            claude_config_dir,
            min_free_ram_gb,
            notify_cmd,
            timeout,
            verify_cmd,
            max_loops,
            critic,
            critic_loops,
            reviewers,
            strict_review,
            negative_test,
            test_patterns,
            keep_worktree,
            merge,
            merge_into,
            allow_main,
            mut protect,
            protect_file,
            mut forbid_command,
            forbid_command_file,
            policy_file,
            max_changed_lines,
            max_changed_files,
            require_check,
            no_lessons,
            skills,
            proof_verify,
            proof_require_artifacts,
            proof_urls,
            proof_fresh_verifier,
            proof_protected,
            preview,
            bg,
            json: as_json,
        }) => {
            let safety = match crate::safety::Safety::parse(&safety) {
                Ok(s) => s,
                Err(e) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                    } else {
                        eprintln!("wb run failed: {e}");
                    }
                    std::process::exit(1);
                }
            };
            if let Some(pf) = &protect_file {
                match load_patterns_file(pf) {
                    Ok(extra) => protect.extend(extra),
                    Err(e) => {
                        if as_json {
                            println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                        } else {
                            eprintln!("wb run failed: {e}");
                        }
                        std::process::exit(1);
                    }
                }
            }
            if let Some(ff) = &forbid_command_file {
                match load_patterns_file(ff) {
                    Ok(extra) => forbid_command.extend(extra),
                    Err(e) => {
                        if as_json {
                            println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                        } else {
                            eprintln!("wb run failed: {e}");
                        }
                        std::process::exit(1);
                    }
                }
            }
            let critic = critic || env_flag_enabled("WB_CRITIC");
            let reviewers = reviewers || env_flag_enabled("WB_REVIEWERS");
            let negative_test = negative_test || env_flag_enabled("WB_NEGATIVE_TEST");
            // before anything detaches or a registry record is written.
            let checked = preflight_route(&policy, &profile, &model, false)
                .and_then(|mut route| harnesses::apply_effort(&mut route, &effort));
            if let Err(e) = checked {
                if as_json {
                    println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                } else {
                    eprintln!("wb run failed: {e}");
                }
                std::process::exit(1);
            }
            if let Some(pp) = plan_profile.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if let Err(e) = preflight_route(&policy, pp, &model, true) {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                    } else {
                        eprintln!("wb run failed: {e}");
                    }
                    std::process::exit(1);
                }
            }
            if let Some(rp) = review_profile.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if let Err(e) = preflight_route(&policy, rp, &model, true) {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                    } else {
                        eprintln!("wb run failed: {e}");
                    }
                    std::process::exit(1);
                }
            }
            if preview {
                let preview_cfg = RunConfig {
                    task,
                    repo_path: repo,
                    workflow,
                    profile,
                    plan_profile,
                    review_profile,
                    mode,
                    policy,
                    policy_file,
                    arch_file: arch,
                    model_override: model,
                    effort,
                    local_url,
                    claude_config_dir,
                    min_free_ram_gb,
                    notify_cmd,
                    keep_worktree,
                    merge_on_approve: merge,
                    timeout_secs: timeout,
                    verify_cmd,
                    max_loops,
                    critic,
                    critic_loops,
                    reviewers,
                    strict_review,
                    negative_test,
                    test_file_patterns: test_patterns,
                    protect_patterns: protect,
                    forbid_command_patterns: forbid_command,
                    merge_into,
                    allow_main,
                    max_changed_lines,
                    max_changed_files,
                    require_check,
                    no_lessons,
                    skills,
                    safety,
                    proof_verify,
                    proof_require_artifacts,
                    proof_urls,
                    proof_fresh_verifier,
                    proof_protected,
                };
                match build_run_preview(&preview_cfg) {
                    Ok(p) => {
                        if as_json {
                            println!("{}", serde_json::to_string_pretty(&p).unwrap_or_default());
                        } else {
                            print_run_preview(&p);
                        }
                    }
                    Err(e) => {
                        if as_json {
                            println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                        } else {
                            eprintln!("wb run --preview failed: {e}");
                        }
                        std::process::exit(1);
                    }
                }
                return;
            }
            if bg {
                let mut fwd: Vec<String> = vec![
                    "run".into(),
                    task.clone(),
                    "--repo".into(),
                    repo.to_string_lossy().to_string(),
                    "--workflow".into(),
                    workflow.clone(),
                    "--profile".into(),
                    profile.clone(),
                    "--mode".into(),
                    mode.clone(),
                    "--policy".into(),
                    policy.clone(),
                    "--safety".into(),
                    safety.as_str().into(),
                    "--min-free-ram-gb".into(),
                    min_free_ram_gb.to_string(),
                    "--timeout".into(),
                    timeout.to_string(),
                    "--max-loops".into(),
                    max_loops.to_string(),
                ];
                if let Some(pp) = &plan_profile {
                    fwd.push("--plan-profile".into());
                    fwd.push(pp.clone());
                }
                if let Some(rp) = &review_profile {
                    fwd.push("--review-profile".into());
                    fwd.push(rp.clone());
                }
                if let Some(ref vc) = verify_cmd {
                    fwd.push("--verify-cmd".into());
                    fwd.push(vc.clone());
                }
                if let Some(ref a) = arch {
                    fwd.push("--arch".into());
                    fwd.push(a.clone());
                }
                if !model.is_empty() {
                    fwd.push("--model".into());
                    fwd.push(model.clone());
                }
                if !effort.is_empty() {
                    fwd.push("--effort".into());
                    fwd.push(effort.clone());
                }
                if !local_url.is_empty() {
                    fwd.push("--local-url".into());
                    fwd.push(local_url.clone());
                }
                if !claude_config_dir.is_empty() {
                    fwd.push("--claude-config-dir".into());
                    fwd.push(claude_config_dir.clone());
                }
                if let Some(ref n) = notify_cmd {
                    fwd.push("--notify-cmd".into());
                    fwd.push(n.clone());
                }
                if critic {
                    fwd.push("--critic".into());
                    fwd.push("--critic-loops".into());
                    fwd.push(critic_loops.to_string());
                }
                if reviewers {
                    fwd.push("--reviewers".into());
                }
                if strict_review {
                    fwd.push("--strict-review".into());
                }
                if negative_test {
                    fwd.push("--negative-test".into());
                }
                for pat in &test_patterns {
                    fwd.push("--test-pattern".into());
                    fwd.push(pat.clone());
                }
                if keep_worktree {
                    fwd.push("--keep-worktree".into());
                }
                if merge {
                    fwd.push("--merge".into());
                }
                if let Some(target) = &merge_into {
                    fwd.push("--merge-into".into());
                    fwd.push(target.clone());
                }
                if allow_main {
                    fwd.push("--allow-main".into());
                }
                for pat in &protect {
                    fwd.push("--protect".into());
                    fwd.push(pat.clone());
                }
                for pat in &forbid_command {
                    fwd.push("--forbid-command".into());
                    fwd.push(pat.clone());
                }
                if let Some(pf) = &policy_file {
                    fwd.push("--policy-file".into());
                    fwd.push(pf.to_string_lossy().to_string());
                }
                if let Some(n) = max_changed_lines {
                    fwd.push("--max-changed-lines".into());
                    fwd.push(n.to_string());
                }
                if let Some(n) = max_changed_files {
                    fwd.push("--max-changed-files".into());
                    fwd.push(n.to_string());
                }
                if require_check {
                    fwd.push("--require-check".into());
                }
                if no_lessons {
                    fwd.push("--no-lessons".into());
                }
                for sk in &skills {
                    fwd.push("--skill".into());
                    fwd.push(sk.clone());
                }
                if proof_verify {
                    fwd.push("--proof-verify".into());
                }
                if proof_require_artifacts {
                    fwd.push("--proof-require-artifacts".into());
                }
                for url in &proof_urls {
                    fwd.push("--proof-url".into());
                    fwd.push(url.clone());
                }
                if proof_fresh_verifier {
                    fwd.push("--proof-fresh-verifier".into());
                }
                for pat in &proof_protected {
                    fwd.push("--proof-protected".into());
                    fwd.push(pat.clone());
                }
                match spawn_detached_self(&fwd) {
                    Ok(pid) => {
                        if as_json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&json!({
                                    "detached": true,
                                    "pid": pid,
                                    "workflow": workflow,
                                    "profile": profile,
                                    "repo": repo.to_string_lossy(),
                                    "min_free_ram_gb": min_free_ram_gb,
                                    "message": "Background factory launched. Poll `wb status --json` or watch live in `wb`."
                                }))
                                .unwrap_or_default()
                            );
                        } else {
                            println!(
                                "Detached background factory spawned (pid={pid}, workflow={workflow}, profile={profile}, ram_guard>={min_free_ram_gb}GB).\n  Watch live: wb\n  Poll JSON : wb status --json"
                            );
                        }
                    }
                    Err(e) => {
                        eprintln!("Failed to detach background run: {e}");
                        std::process::exit(1);
                    }
                }
                return;
            }

            let cfg = RunConfig {
                task,
                repo_path: repo,
                workflow,
                profile,
                plan_profile,
                review_profile,
                mode,
                policy,
                policy_file,
                arch_file: arch,
                model_override: model,
                effort,
                local_url,
                claude_config_dir,
                min_free_ram_gb,
                notify_cmd,
                keep_worktree,
                merge_on_approve: merge,
                timeout_secs: timeout,
                verify_cmd,
                max_loops,
                critic,
                critic_loops,
                reviewers,
                strict_review,
                negative_test,
                test_file_patterns: test_patterns,
                protect_patterns: protect,
                forbid_command_patterns: forbid_command,
                merge_into,
                allow_main,
                max_changed_lines,
                max_changed_files,
                require_check,
                no_lessons,
                skills,
                safety,
                proof_verify,
                proof_require_artifacts,
                proof_urls,
                proof_fresh_verifier,
                proof_protected,
            };
            match run_factory(cfg) {
                Ok(summary) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&summary).unwrap_or_default());
                    } else {
                        println!(
                            "[{}] {} | profile={} | branch={} | Estimated cost {} | {:.1}s",
                            summary.status.to_uppercase(),
                            summary.run_id,
                            summary.profile,
                            summary.branch,
                            run_cost_text(summary.cost_usd),
                            summary.duration_s
                        );
                        show!("  {}", summary.summary);
                        if let Some(c) = &summary.critic_report {
                            println!("  Plan risk: {} (critic: {})", c.risk, c.verdict);
                        }
                        if let Some(p) = &summary.proof_report {
                            println!(
                                "  Proof: {} (sha={}, artifact={})",
                                p.status.display_tag(),
                                p.candidate_sha.chars().take(8).collect::<String>(),
                                p.proof_json_path
                            );
                        }
                        if summary.status == "awaiting_approval" {
                            show!("\n--- Plan Preview ---\n{}{}\n", summary.plan_preview, cut_note(&summary));
                            println!("Next steps:");
                            println!("  wb resume {} --approve", summary.run_id);
                            println!("  wb resume {} --reply \"your feedback\"", summary.run_id);
                            println!("  wb resume {} --reject", summary.run_id);
                        }
                    }
                    let code = run_exit_code(&summary.status);
                    if code != 0 {
                        std::process::exit(code);
                    }
                }
                Err(e) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                    } else {
                        eprintln!("wb run failed: {e}");
                    }
                    std::process::exit(1);
                }
            }
        }
        Some(Commands::Resume {
            id,
            approve,
            reject,
            reply,
            profile,
            timeout,
            verify_cmd,
            max_loops,
            recheck,
            bg,
            json: as_json,
        }) => {
            let db = RegistryDb::open_default().expect("registry open");
            if !approve && !reject && reply.is_none() {
                // With no option, only a run stopped while planning for a risky command is taken:
                // it goes back to the plan pause.
                let reviewable = resolve_target_id(&db, &id)
                    .ok()
                    .and_then(|rid| db.get(&rid).ok().flatten())
                    .is_some_and(|rec| engine::can_review_planning_stop(&rec));
                if !reviewable {
                    eprintln!("Specify one of: --approve, --reject, or --reply \"feedback\"");
                    std::process::exit(2);
                }
            }
            let resolved_id = match resolve_target_id(&db, &id) {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            if !reject {
                // Checked here as well as in the resume itself, so a detached resume is refused
                // before anything is spawned and the caller sees the reason.
                let refusal = db.get(&resolved_id).ok().flatten().and_then(|rec| engine::guard_hold_refusal(&rec, approve));
                if let Some(why) = refusal {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&json!({"error": why})).unwrap_or_default());
                    } else {
                        eprintln!("wb resume failed: {why}");
                    }
                    std::process::exit(1);
                }
            }
            if recheck {
                // Checked here as well as in the resume itself, so a detached resume is refused
                // before anything is spawned and the caller sees the reason.
                let refusal = if !approve || reject || reply.is_some() || profile.is_some() {
                    Some("`--recheck` goes with `--approve` only (no --reject, --reply or --profile).".to_string())
                } else {
                    match db.get(&resolved_id) {
                        Ok(Some(rec)) if engine::can_recheck(&rec) => None,
                        Ok(Some(rec)) => Some(engine::not_held_back_message(&rec)),
                        _ => Some(format!("Run `{resolved_id}` not found in global registry")),
                    }
                };
                if let Some(why) = refusal {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&json!({"error": why})).unwrap_or_default());
                    } else {
                        eprintln!("wb resume failed: {why}");
                    }
                    std::process::exit(1);
                }
            }
            if bg {
                let mut fwd = vec!["resume".into(), resolved_id.clone()];
                if approve {
                    fwd.push("--approve".into());
                }
                if recheck {
                    fwd.push("--recheck".into());
                }
                if reject {
                    fwd.push("--reject".into());
                }
                if let Some(ref r) = reply {
                    fwd.push("--reply".into());
                    fwd.push(r.clone());
                }
                if let Some(ref p) = profile {
                    fwd.push("--profile".into());
                    fwd.push(p.clone());
                }
                if let Some(t) = timeout {
                    fwd.push("--timeout".into());
                    fwd.push(t.to_string());
                }
                if let Some(ref vc) = verify_cmd {
                    fwd.push("--verify-cmd".into());
                    fwd.push(vc.clone());
                }
                if let Some(ml) = max_loops {
                    fwd.push("--max-loops".into());
                    fwd.push(ml.to_string());
                }
                match spawn_detached_self(&fwd) {
                    Ok(pid) => {
                        if as_json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&json!({
                                    "detached": true,
                                    "pid": pid,
                                    "run_id": resolved_id,
                                    "approve": approve,
                                    "reject": reject,
                                }))
                                .unwrap_or_default()
                            );
                        } else {
                            println!("Detached resume spawned for `{resolved_id}` (pid={pid}). Watch live in `wb` or `wb list`.");
                        }
                    }
                    Err(e) => {
                        eprintln!("Failed detaching resume: {e}");
                        std::process::exit(1);
                    }
                }
                return;
            }
            let r_opts = ResumeOpts {
                profile_override: profile,
                timeout_override: timeout,
                verify_cmd_override: verify_cmd,
                max_loops_override: max_loops,
                recheck_only: recheck,
            };
            match resume_run_with_opts(&resolved_id, approve, reject, reply.as_deref(), r_opts) {
                Ok(summary) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&summary).unwrap_or_default());
                    } else {
                        println!(
                            "[{}] {} | branch={} | Estimated cost {} | {:.1}s\n  {}",
                            summary.status.to_uppercase(),
                            summary.run_id,
                            summary.branch,
                            run_cost_text(summary.cost_usd),
                            summary.duration_s,
                            summary.summary
                        );
                        if let Some(c) = &summary.critic_report {
                            println!("  Plan risk: {} (critic: {})", c.risk, c.verdict);
                        }
                        if let Some(p) = &summary.proof_report {
                            println!(
                                "  Proof: {} (sha={}, artifact={})",
                                p.status.display_tag(),
                                p.candidate_sha.chars().take(8).collect::<String>(),
                                p.proof_json_path
                            );
                        }
                        if summary.status == "awaiting_approval" && !summary.plan_preview.is_empty() {
                            show!("\n--- Revised Plan Preview ---\n{}{}", summary.plan_preview, cut_note(&summary));
                        }
                    }
                }
                Err(e) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                    } else {
                        eprintln!("wb resume failed: {e}");
                    }
                    std::process::exit(1);
                }
            }
        }
        Some(Commands::Batch {
            file,
            repo,
            workers,
            profile,
            workflow,
            mode,
            safety,
            min_free_ram_gb,
            timeout,
            critic,
            critic_loops,
            reviewers,
            strict_review,
            negative_test,
            test_patterns,
            merge_into,
            allow_main,
            mut protect,
            protect_file,
            mut forbid_command,
            forbid_command_file,
            max_changed_lines,
            max_changed_files,
            require_check,
            require_success,
            replay,
            json: as_json,
        }) => {
            let safety = match crate::safety::Safety::parse(&safety) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("wb batch failed: {e}");
                    std::process::exit(1);
                }
            };
            if let Some(pf) = &protect_file {
                match load_patterns_file(pf) {
                    Ok(extra) => protect.extend(extra),
                    Err(e) => {
                        eprintln!("wb batch failed: {e}");
                        std::process::exit(1);
                    }
                }
            }
            if let Some(ff) = &forbid_command_file {
                match load_patterns_file(ff) {
                    Ok(extra) => forbid_command.extend(extra),
                    Err(e) => {
                        eprintln!("wb batch failed: {e}");
                        std::process::exit(1);
                    }
                }
            }
            let critic = critic || env_flag_enabled("WB_CRITIC");
            let reviewers = reviewers || env_flag_enabled("WB_REVIEWERS");
            let negative_test = negative_test || env_flag_enabled("WB_NEGATIVE_TEST");
            let raw = match fs::read_to_string(&file) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("Cannot read batch file {}: {e}", file.display());
                    std::process::exit(1);
                }
            };
            let mut items: Vec<BatchTaskItem> = match serde_json::from_str(&raw) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("Invalid batch JSON: {e}");
                    std::process::exit(1);
                }
            };
            if let Err(e) = validate_batch_graph(&items) {
                if as_json {
                    println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                } else {
                    eprintln!("wb batch failed: {e}");
                }
                std::process::exit(1);
            }
            if replay {
                for item in &mut items {
                    item.profile = "replay".into();
                }
            }
            let base_cfg = RunConfig {
                task: String::new(),
                repo_path: repo,
                workflow,
                profile: if replay { "replay".into() } else { profile },
                plan_profile: None,
                review_profile: None,
                mode,
                policy: "default".into(),
                policy_file: None,
                arch_file: None,
                model_override: String::new(),
                effort: String::new(),
                local_url: String::new(),
                claude_config_dir: String::new(),
                min_free_ram_gb,
                notify_cmd: None,
                keep_worktree: false,
                merge_on_approve: false,
                timeout_secs: timeout,
                verify_cmd: None,
                max_loops: 1,
                critic,
                critic_loops,
                reviewers,
                strict_review,
                negative_test,
                test_file_patterns: test_patterns,
                protect_patterns: protect,
                forbid_command_patterns: forbid_command,
                merge_into,
                allow_main,
                max_changed_lines,
                max_changed_files,
                require_check,
                no_lessons: false,
                skills: Vec::new(),
                safety,
                proof_verify: false,
                proof_require_artifacts: false,
                proof_urls: Vec::new(),
                proof_fresh_verifier: false,
                proof_protected: Vec::new(),
            };
            let results = run_batch(items, base_cfg, workers);
            let mut ok_list = Vec::new();
            let mut err_list = Vec::new();
            for r in results {
                match r {
                    Ok(s) => ok_list.push(s),
                    Err(e) => err_list.push(e),
                }
            }
            let succeeded = ok_list.iter().filter(|s| s.batch_succeeded()).count();
            let all_succeeded = succeeded > 0 && succeeded == ok_list.len() && err_list.is_empty();
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "all_succeeded": all_succeeded,
                        "completed": ok_list,
                        "errors": err_list,
                    }))
                    .unwrap_or_default()
                );
            } else {
                println!(
                    "Batch finished: {} succeeded, {} incomplete or unsuccessful, {} errors (RAM guard >= {:.1} GB)",
                    succeeded,
                    ok_list.len() - succeeded,
                    err_list.len(),
                    min_free_ram_gb
                );
                for s in &ok_list {
                    println!(
                        "  [{}] {} ({}) | Estimated cost {} | {:.1}s | {}",
                        s.status.to_uppercase(),
                        s.run_id,
                        s.profile,
                        run_cost_text(s.cost_usd),
                        s.duration_s,
                        s.summary
                    );
                }
                for e in &err_list {
                    eprintln!("  [ERR] {e}");
                }
            }
            if !err_list.is_empty() || (require_success && !all_succeeded) {
                std::process::exit(1);
            }
        }
        Some(Commands::List {
            limit,
            awaiting,
            active,
            archived,
            json: as_json,
        }) => {
            let db = match RegistryDb::open_default() {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("Registry error: {e}");
                    std::process::exit(1);
                }
            };
            let filter = if awaiting {
                "awaiting"
            } else if active {
                "active"
            } else if archived {
                "archived"
            } else {
                "all"
            };
            print_numbered_list(&db, filter, limit, as_json);
        }
        Some(Commands::Attach { target }) => {
            if let Err(e) = interactive_attach(target) {
                eprintln!("wb attach: {e}");
                std::process::exit(1);
            }
        }
        Some(Commands::Approve {
            target,
            profile,
            timeout,
            verify_cmd,
            max_loops,
            note,
            bg,
            fg,
            json: as_json,
            comment,
        }) => {
            let db = RegistryDb::open_default().expect("registry open");
            let id = match resolve_target_id(&db, &target) {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            let combined_note = match (note, comment.is_empty()) {
                (Some(n), true) => Some(n),
                (Some(n), false) => Some(format!("{n}\n{}", comment.join(" "))),
                (None, false) => Some(comment.join(" ")),
                (None, true) => None,
            };
            // Refused here as well as in the resume itself, so nothing is spawned in the
            // background for a run that approval cannot continue.
            if let Some(why) = db.get(&id).ok().flatten().and_then(|rec| engine::guard_hold_refusal(&rec, true)) {
                if as_json {
                    println!("{}", serde_json::to_string_pretty(&json!({"error": why})).unwrap_or_default());
                } else {
                    eprintln!("wb approve failed: {why}");
                }
                std::process::exit(1);
            }
            let run_detached = bg || (!fg && !as_json);
            if run_detached {
                let mut fwd = vec!["resume".into(), id.clone(), "--approve".into()];
                if let Some(ref n) = combined_note {
                    fwd.push("--reply".into());
                    fwd.push(n.clone());
                }
                if let Some(ref p) = profile {
                    fwd.push("--profile".into());
                    fwd.push(p.clone());
                }
                if let Some(t) = timeout {
                    fwd.push("--timeout".into());
                    fwd.push(t.to_string());
                }
                if let Some(ref vc) = verify_cmd {
                    fwd.push("--verify-cmd".into());
                    fwd.push(vc.clone());
                }
                if let Some(ml) = max_loops {
                    fwd.push("--max-loops".into());
                    fwd.push(ml.to_string());
                }
                match spawn_detached_self(&fwd) {
                    Ok(pid) => {
                        if as_json {
                            println!("{}", serde_json::to_string_pretty(&json!({"detached": true, "pid": pid, "run_id": id})).unwrap_or_default());
                        } else {
                            println!("✓ Approved `{id}` in background (pid={pid}). Watch live in `wb` or wait for email.");
                        }
                    }
                    Err(e) => {
                        eprintln!("Failed detaching approve: {e}");
                        std::process::exit(1);
                    }
                }
                return;
            }
            let r_opts = ResumeOpts {
                profile_override: profile,
                timeout_override: timeout,
                verify_cmd_override: verify_cmd,
                max_loops_override: max_loops,
                recheck_only: false,
            };
            match resume_run_with_opts(&id, true, false, combined_note.as_deref(), r_opts) {
                Ok(summary) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&summary).unwrap_or_default());
                    } else {
                        println!(
                            "[{}] {} | branch={} | Estimated cost {} | {:.1}s\n  {}",
                            summary.status.to_uppercase(),
                            summary.run_id,
                            summary.branch,
                            run_cost_text(summary.cost_usd),
                            summary.duration_s,
                            summary.summary
                        );
                    }
                }
                Err(e) => {
                    eprintln!("wb approve failed: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some(Commands::Switch {
            target,
            profile,
            timeout,
            note,
        }) => {
            let db = RegistryDb::open_default().expect("registry open");
            let id = match resolve_target_id(&db, &target) {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            let Some(rec) = db.get(&id).unwrap_or(None) else {
                eprintln!("Instance `{id}` not found.");
                std::process::exit(1);
            };
            // Check the run's stored policy before touching the running worker, so a switch the
            // policy refuses never kills a healthy run.
            if let Ok(cp) = serde_json::from_str::<CheckpointData>(&rec.checkpoint_json) {
                let target = harnesses::resolve_profile_for_policy(&cp.config.policy, &profile);
                if let Err(e) = check_policy_allows_profile(&cp.config.policy, &target) {
                    eprintln!("wb switch refused: {e}");
                    std::process::exit(1);
                }
            }
            // Switching resumes with an approval. A run that a safety check stopped or holds
            // needs that approval from the operator, in so many words.
            if engine::held_by_safety_check(&rec) {
                eprintln!(
                    "wb switch refused: a safety check holds run `{id}`, and switching would approve it. {}",
                    engine::guard_next_step(&rec).unwrap_or_default()
                );
                std::process::exit(1);
            }
            let was_running = rec.status == "running";
            if was_running && rec.pid > 0 && crate::system::is_wb_process(rec.pid as u32, &rec.pid_ns) {
                terminate_pid(rec.pid as u32);
                let _ = db.append_event(
                    &id,
                    "yellow",
                    &format!("[SWITCH] Terminated pid {} to switch profile `{}` -> `{}`", rec.pid, rec.profile_id, profile),
                );
            }
            let has_cp = serde_json::from_str::<CheckpointData>(&rec.checkpoint_json).is_ok();
            let cont_note = if note.is_empty() {
                format!("Switched harness profile to `{profile}` — inspect current workspace/git status first and continue seamlessly from where the previous worker left off.")
            } else {
                note.join(" ")
            };
            if has_cp {
                let mut fwd = vec![
                    "resume".into(),
                    id.clone(),
                    "--approve".into(),
                    "--profile".into(),
                    profile.clone(),
                    "--reply".into(),
                    cont_note,
                ];
                if let Some(t) = timeout {
                    fwd.push("--timeout".into());
                    fwd.push(t.to_string());
                }
                match spawn_detached_self(&fwd) {
                    Ok(pid) => println!("✓ Switched `{id}` -> `{profile}` and resumed from checkpoint in background (pid={pid})."),
                    Err(e) => {
                        eprintln!("wb switch failed: {e}");
                        std::process::exit(1);
                    }
                }
            } else {
                let _ = db.set_status(&id, "archived", &format!("Replaced via `wb switch -> {profile}`"));
                let fwd = vec![
                    "run".into(),
                    rec.task.clone(),
                    "--workflow".into(),
                    "explain-loop".into(),
                    "--profile".into(),
                    profile.clone(),
                    "--min-free-ram-gb".into(),
                    "2.0".into(),
                    "--timeout".into(),
                    timeout.unwrap_or(1800).to_string(),
                ];
                match spawn_detached_self(&fwd) {
                    Ok(pid) => println!("✓ Archived pre-checkpoint `{id}` and relaunched via `{profile}` in background (pid={pid})."),
                    Err(e) => {
                        eprintln!("wb switch relaunch failed: {e}");
                        std::process::exit(1);
                    }
                }
            }
        }
        Some(Commands::Reject {
            target,
            json: as_json,
        }) => {
            let db = RegistryDb::open_default().expect("registry open");
            let id = match resolve_target_id(&db, &target) {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            match resume_run(&id, false, true, None) {
                Ok(summary) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&summary).unwrap_or_default());
                    } else {
                        println!("[{}] {} — {}", summary.status.to_uppercase(), summary.run_id, summary.summary);
                    }
                }
                Err(e) => {
                    eprintln!("wb reject failed: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some(Commands::Retry {
            target,
            profile,
            timeout,
            bg,
            fg,
        }) => {
            let db = RegistryDb::open_default().expect("registry open");
            let id = match resolve_target_id(&db, &target) {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            let Some(rec) = db.get(&id).unwrap_or(None) else {
                eprintln!("Instance `{id}` not found.");
                std::process::exit(1);
            };
            let cp = serde_json::from_str::<CheckpointData>(&rec.checkpoint_json).ok();
            let repo_path = cp
                .as_ref()
                .map(|c| c.config.repo_path.clone())
                .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            let workflow = cp
                .as_ref()
                .map(|c| c.config.workflow.clone())
                .unwrap_or_else(|| "explain-loop".into());
            let new_profile = profile.unwrap_or_else(|| rec.profile_id.clone());
            let arch = cp.as_ref().and_then(|c| c.config.arch_file.clone());
            // The retry keeps the run's policy; check it before the old run is archived.
            let policy = cp.as_ref().map(|c| c.config.policy.clone()).unwrap_or_else(|| "default".into());
            if let Err(e) = preflight_policy(&policy, &new_profile) {
                eprintln!("wb retry refused: {e}");
                std::process::exit(1);
            }
            let _ = db.set_status(&id, "archived", "Replaced by `wb retry`");

            let run_detached = bg || !fg;
            if run_detached {
                let mut fwd = vec![
                    "run".into(),
                    rec.task.clone(),
                    "--repo".into(),
                    repo_path.to_string_lossy().to_string(),
                    "--workflow".into(),
                    workflow.clone(),
                    "--profile".into(),
                    new_profile.clone(),
                    "--policy".into(),
                    policy.clone(),
                    "--min-free-ram-gb".into(),
                    "2.0".into(),
                    "--timeout".into(),
                    timeout.to_string(),
                ];
                if let Some(a) = &arch {
                    fwd.push("--arch".into());
                    fwd.push(a.clone());
                }
                if let Some(c) = &cp {
                    fwd.push("--safety".into());
                    fwd.push(c.config.safety.as_str().into());
                    if c.config.critic {
                        fwd.push("--critic".into());
                        fwd.push("--critic-loops".into());
                        fwd.push(c.config.critic_loops.to_string());
                    }
                    if c.config.reviewers {
                        fwd.push("--reviewers".into());
                    }
                    if c.config.strict_review {
                        fwd.push("--strict-review".into());
                    }
                    if c.config.negative_test {
                        fwd.push("--negative-test".into());
                    }
                    for pat in &c.config.test_file_patterns {
                        fwd.push("--test-pattern".into());
                        fwd.push(pat.clone());
                    }
                }
                match spawn_detached_self(&fwd) {
                    Ok(pid) => println!(
                        "✓ Retrying `{id}` cleanly via `{new_profile}` in background (pid={pid}). Watch live in `wb`."
                    ),
                    Err(e) => {
                        eprintln!("wb retry failed: {e}");
                        std::process::exit(1);
                    }
                }
            } else {
                match run_factory(RunConfig {
                    task: rec.task,
                    repo_path,
                    workflow,
                    profile: new_profile,
                    plan_profile: cp.as_ref().and_then(|c| c.config.plan_profile.clone()),
                    review_profile: cp.as_ref().and_then(|c| c.config.review_profile.clone()),
                    mode: rec.autonomy,
                    policy,
                    policy_file: cp.as_ref().and_then(|c| c.config.policy_file.clone()),
                    arch_file: arch,
                    model_override: String::new(),
                    effort: String::new(),
                    local_url: String::new(),
                    claude_config_dir: String::new(),
                    min_free_ram_gb: 2.0,
                    notify_cmd: None,
                    keep_worktree: false,
                    merge_on_approve: false,
                    timeout_secs: timeout,
                    verify_cmd: cp.as_ref().and_then(|c| c.config.verify_cmd.clone()),
                    max_loops: cp.as_ref().map(|c| c.config.max_loops).unwrap_or(1),
                    critic: cp.as_ref().map(|c| c.config.critic).unwrap_or(false),
                    critic_loops: cp.as_ref().map(|c| c.config.critic_loops).unwrap_or(2),
                    reviewers: cp.as_ref().map(|c| c.config.reviewers).unwrap_or(false),
                    strict_review: cp.as_ref().map(|c| c.config.strict_review).unwrap_or(false),
                    negative_test: cp.as_ref().map(|c| c.config.negative_test).unwrap_or(false),
                    test_file_patterns: cp.as_ref().map(|c| c.config.test_file_patterns.clone()).unwrap_or_default(),
                    protect_patterns: cp.as_ref().map(|c| c.config.protect_patterns.clone()).unwrap_or_default(),
                    forbid_command_patterns: cp.as_ref().map(|c| c.config.forbid_command_patterns.clone()).unwrap_or_default(),
                    merge_into: cp.as_ref().and_then(|c| c.config.merge_into.clone()),
                    allow_main: cp.as_ref().map(|c| c.config.allow_main).unwrap_or(false),
                    max_changed_lines: cp.as_ref().and_then(|c| c.config.max_changed_lines),
                    max_changed_files: cp.as_ref().and_then(|c| c.config.max_changed_files),
                    require_check: cp.as_ref().map(|c| c.config.require_check).unwrap_or(false),
                    no_lessons: cp.as_ref().map(|c| c.config.no_lessons).unwrap_or(false),
                    skills: cp.as_ref().map(|c| c.config.skills.clone()).unwrap_or_default(),
                    safety: cp.as_ref().map(|c| c.config.safety).unwrap_or_default(),
                    proof_verify: cp.as_ref().map(|c| c.config.proof_verify).unwrap_or(false),
                    proof_require_artifacts: cp.as_ref().map(|c| c.config.proof_require_artifacts).unwrap_or(false),
                    proof_urls: cp.as_ref().map(|c| c.config.proof_urls.clone()).unwrap_or_default(),
                    proof_fresh_verifier: cp.as_ref().map(|c| c.config.proof_fresh_verifier).unwrap_or(false),
                    proof_protected: cp.as_ref().map(|c| c.config.proof_protected.clone()).unwrap_or_default(),
                }) {
                    Ok(s) => println!("[{}] {} — {}", s.status.to_uppercase(), s.run_id, s.summary),
                    Err(e) => {
                        eprintln!("wb retry failed: {e}");
                        std::process::exit(1);
                    }
                }
            }
        }
        Some(Commands::Reply {
            target,
            execute,
            bg,
            fg,
            json: as_json,
            expected_reply_revision,
            report_claim,
            follow_up_revision,
            feedback,
        }) => {
            let text = feedback.join(" ");
            let detached = bg || (!fg && !as_json);
            let checked = expected_reply_revision.is_some();
            let result = if let Some(version) = expected_reply_revision {
                checked_reply::Request::new(version, report_claim).send(&target, execute, &text, detached)
            } else if let Some(version) = follow_up_revision {
                checked_reply::Request::follow_up(version, report_claim).send(&target, execute, &text, detached)
            } else {
                send_reply(&target, execute, &text, detached)
            };
            match result {
                Ok(Some(summary)) => print_reply(&summary, as_json),
                Ok(None) => {}
                Err(why) => {
                    if as_json && !checked {
                        println!("{}", json!({"error": why}));
                    } else {
                        eprintln!("wb reply failed: {why}");
                    }
                    std::process::exit(checked_reply::exit_code(&why));
                }
            }
        }
        Some(Commands::Status {
            target,
            limit,
            filter,
            json: as_json,
        }) => {
            let db = match RegistryDb::open_default() {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("Registry error: {e}");
                    std::process::exit(1);
                }
            };
            if let Some(t) = target {
                let resolved_id = match resolve_target_id(&db, &t) {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        std::process::exit(1);
                    }
                };
                let rec = db.get(&resolved_id).unwrap_or(None);
                let events = db.list_events_for(&resolved_id, limit).unwrap_or_default();
                let cp_opt = rec
                    .as_ref()
                    .and_then(|r| serde_json::from_str::<CheckpointData>(&r.checkpoint_json).ok());
                let plan_preview = cp_opt.as_ref().map(|c| c.plan_text.clone()).unwrap_or_default();
                if as_json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "instance": rec.as_ref().map(instance_json),
                            "reply_revision": rec.as_ref().zip(cp_opt.as_ref()).and_then(|(r, cp)| checked_reply::revision(r, cp)),
                            "plan_preview": plan_preview,
                            "critic_report": cp_opt.as_ref().and_then(|c| c.critic_report.clone()),
                            "reviewer_reports": cp_opt.as_ref().map(|c| c.reviewer_reports.clone()).unwrap_or_default(),
                            "negative_test_report": cp_opt.as_ref().and_then(|c| c.negative_test_report.clone()),
                            "guard_findings": cp_opt.as_ref().map(|c| c.guard_findings.clone()).unwrap_or_default(),
                            "safety_note": rec.as_ref().and_then(engine::guard_next_step),
                            "guard_config": cp_opt.as_ref().map(|c| json!({
                                "protect_patterns": c.config.protect_patterns,
                                "forbid_command_patterns": c.config.forbid_command_patterns,
                                "merge_into": c.config.merge_into,
                                "allow_main": c.config.allow_main,
                                "max_changed_lines": c.config.max_changed_lines,
                                "max_changed_files": c.config.max_changed_files,
                                "require_check": c.config.require_check,
                            })),
                            "events": events,
                        }))
                        .unwrap_or_default()
                    );
                } else if let Some(r) = rec {
                    println!(
                        "{} | {} | status={} | stage={} ({}%) | Estimated cost {}",
                        r.instance_id, r.harness, r.status, r.stage_label, r.progress_pct, run_cost_text(r.cost_usd)
                    );
                    show!("Task: {}", r.task);
                    if r.status == "running" && !r.bubble.is_empty() {
                        show!("Progress: {}", r.bubble);
                    }
                    if let Some(cp) = &cp_opt {
                        print_optional_check_reports(cp);
                    }
                    if let Some(next) = engine::guard_next_step(&r) {
                        show!("Safety: {next}");
                    }
                    if !plan_preview.is_empty() {
                        show!("\n--- Latest Output / Plan ---\n{plan_preview}\n");
                    }
                    for ev in events {
                        show!("  [{}] {}", ev.instance_id, ev.message);
                    }
                }
                return;
            }
            print_numbered_list(&db, &filter, limit, as_json);
        }
        Some(Commands::Logs {
            id,
            limit,
            json: as_json,
        }) => {
            let db = match RegistryDb::open_default() {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("Registry error: {e}");
                    std::process::exit(1);
                }
            };
            let resolved_id = resolve_target_id(&db, &id).unwrap_or(id);
            let rec = db.get(&resolved_id).unwrap_or(None);
            let events = db.list_events_for(&resolved_id, limit).unwrap_or_default();
            let cp_opt = rec
                .as_ref()
                .and_then(|r| serde_json::from_str::<CheckpointData>(&r.checkpoint_json).ok());
            let plan_preview = cp_opt.as_ref().map(|c| c.plan_text.clone()).unwrap_or_default();
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "instance": rec,
                        "plan_preview": plan_preview,
                        "critic_report": cp_opt.as_ref().and_then(|c| c.critic_report.clone()),
                        "reviewer_reports": cp_opt.as_ref().map(|c| c.reviewer_reports.clone()).unwrap_or_default(),
                        "negative_test_report": cp_opt.as_ref().and_then(|c| c.negative_test_report.clone()),
                        "guard_findings": cp_opt.as_ref().map(|c| c.guard_findings.clone()).unwrap_or_default(),
                        "guard_config": cp_opt.as_ref().map(|c| json!({
                            "protect_patterns": c.config.protect_patterns,
                            "forbid_command_patterns": c.config.forbid_command_patterns,
                            "merge_into": c.config.merge_into,
                            "allow_main": c.config.allow_main,
                            "max_changed_lines": c.config.max_changed_lines,
                            "max_changed_files": c.config.max_changed_files,
                            "require_check": c.config.require_check,
                        })),
                        "events": events,
                    }))
                    .unwrap_or_default()
                );
            } else {
                if let Some(r) = rec {
                    println!(
                        "{} | {} | status={} | stage={} ({}%) | Estimated cost {}",
                        r.instance_id, r.harness, r.status, r.stage_label, r.progress_pct, run_cost_text(r.cost_usd)
                    );
                    show!("Task: {}", r.task);
                    if let Some(cp) = &cp_opt {
                        print_optional_check_reports(cp);
                    }
                    if !plan_preview.is_empty() {
                        show!("\n--- Latest Output / Plan ---\n{plan_preview}\n");
                    }
                } else {
                    println!("Instance `{resolved_id}` not found in registry.");
                }
                for ev in events {
                    show!("  [{}] {}", ev.instance_id, ev.message);
                }
            }
        }
        Some(Commands::Stop { id }) => {
            let db = RegistryDb::open_default().expect("registry open");
            let resolved_id = resolve_target_id(&db, &id).unwrap_or(id);
            if let Ok(Some(rec)) = db.get(&resolved_id) {
                if rec.status == "running"
                    && rec.pid > 0
                    && crate::system::is_wb_process(rec.pid as u32, &rec.pid_ns)
                {
                    terminate_pid(rec.pid as u32);
                }
                if let Ok(cp) = serde_json::from_str::<CheckpointData>(&rec.checkpoint_json) {
                    cleanup_run_negtest_worktrees(&cp);
                }
            }
            match db.set_status(&resolved_id, "stopped", "Stopped by operator via `wb stop`") {
                Ok(true) => println!("Marked `{resolved_id}` as stopped."),
                Ok(false) => {
                    eprintln!("Instance `{resolved_id}` not found.");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("Error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some(Commands::Archive { id, restore }) => {
            let db = RegistryDb::open_default().expect("registry open");
            let resolved_id = resolve_target_id(&db, &id).unwrap_or(id);
            let new_st = if restore { "completed" } else { "archived" };
            let msg = if restore {
                "Restored from archive"
            } else {
                "Archived by operator"
            };
            match db.set_status(&resolved_id, new_st, msg) {
                Ok(true) => println!("Updated `{resolved_id}` -> {new_st}."),
                Ok(false) => {
                    eprintln!("Instance `{resolved_id}` not found.");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("Error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some(Commands::Prove {
            configs,
            require_solved,
            min_free_ram_gb,
            timeout,
            out_dir,
        }) => {
            println!(
                "Launching Pure Rust simultaneous proof across {} harness(es): {:?}",
                configs.len(),
                configs
            );
            println!("Hardware: {}", describe_memory_banner());
            match run_simultaneous_prove(configs, min_free_ram_gb, timeout, &out_dir) {
                Ok((out_path, all_solved)) => {
                    println!("Saved Pure Rust multi-harness proof -> {}", out_path.display());
                    if let Ok(raw) = fs::read_to_string(&out_path) {
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                            if let Some(cells) = v.get("cells").and_then(|c| c.as_array()) {
                                for c in cells {
                                    println!(
                                        "  {:<18} {:<26} {:<6} {:>6.1}s  {}",
                                        c["config_id"].as_str().unwrap_or(""),
                                        c["case_id"].as_str().unwrap_or(""),
                                        if c["solved"].as_bool().unwrap_or(false) { "PASS" } else { "FAIL" },
                                        c["duration_s"].as_f64().unwrap_or(0.0),
                                        estimate_label(c["cost_usd"].as_f64().unwrap_or_default()),
                                    );
                                }
                            }
                        }
                    }
                    if require_solved && !all_solved {
                        eprintln!("At least one proof case was not solved.");
                        std::process::exit(1);
                    }
                }
                Err(e) => {
                    eprintln!("wb prove failed: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some(Commands::Models { json: as_json }) => {
            let eps = probe_loopback_endpoints();
            if as_json {
                println!("{}", serde_json::to_string_pretty(&eps).unwrap_or_default());
            } else if eps.is_empty() {
                println!("No local OpenAI-compatible LLM endpoints detected on 127.0.0.1.");
            } else {
                println!("Detected {} local LLM endpoint(s):", eps.len());
                for e in eps {
                    println!(
                        "  {} ({}, {}ms) -> models: {}",
                        e.url,
                        e.kind,
                        e.latency_ms,
                        if e.models.is_empty() {
                            "(loaded)".into()
                        } else {
                            e.models.join(", ")
                        }
                    );
                }
            }
        }
        Some(Commands::Harnesses { json: as_json }) => {
            let probes = probe_all_clis();
            if as_json {
                println!("{}", serde_json::to_string_pretty(&probes).unwrap_or_default());
            } else {
                println!("Installed Agent Harnesses:");
                for p in probes {
                    let badge = if p.available { "[OK]" } else { "[--]" };
                    println!("  {badge} {:<8} {:<24} {}", p.id, p.name, p.path);
                }
            }
        }
        Some(Commands::Doctor {
            profile,
            model,
            read_only,
            policy,
            json: as_json,
        }) => {
            if !run_doctor_cmd(&profile, &model, read_only, &policy, as_json) {
                std::process::exit(1);
            }
        }
        Some(Commands::Scan {
            path,
            json: as_json,
        }) => run_scan_cmd(&path, as_json),
        Some(Commands::Events {
            run,
            since,
            limit,
            kind,
            newest,
            follow,
            json: as_json,
        }) => run_events_cmd(run.as_deref(), since, limit, &kind, newest, follow, as_json),
        Some(Commands::WatchEvents {
            watcher_id,
            once,
            dry_run,
            stall_secs,
            interval,
            json: as_json,
        }) => run_watch_events_cmd(&watcher_id, once, dry_run, stall_secs, interval, as_json),
        Some(Commands::Swarm { action }) => run_swarm_cmd(action),
        Some(Commands::Lessons { action }) => match action {
            LessonsAction::List { repo, json: as_json } => {
                match lessons::list_lessons(repo.as_deref()) {
                    Ok(items) => {
                        if as_json {
                            println!("{}", serde_json::to_string_pretty(&items).unwrap_or_default());
                        } else if items.is_empty() {
                            println!("No lessons recorded.");
                        } else {
                            for item in items {
                                println!(
                                    "[{}] {} ({}) {} — {}",
                                    item.category, item.id, item.run_id, item.summary, item.lesson
                                );
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("wb lessons list failed: {e}");
                        std::process::exit(1);
                    }
                }
            }
            LessonsAction::Clear { repo } => match lessons::clear_lessons(repo.as_deref()) {
                Ok(removed) => println!("Cleared {removed} lesson(s)."),
                Err(e) => {
                    eprintln!("wb lessons clear failed: {e}");
                    std::process::exit(1);
                }
            },
        },
        Some(Commands::Notify { action }) => match action {
            NotifyAction::Setup {
                from,
                to,
                password_file,
                password,
                smtp_host,
                smtp_port,
                prefix,
            } => {
                if let Some(pw) = password {
                    if let Err(e) = save_secret("smtp_app_password", &pw) {
                        eprintln!("Failed saving SMTP app password to vault: {e}");
                        std::process::exit(1);
                    }
                }
                let cfg = notify::NotifyConfig {
                    enabled: true,
                    smtp_host,
                    smtp_port,
                    from_email: from,
                    to_email: to,
                    password_file,
                    vault_key: "smtp_app_password".into(),
                    subject_prefix: prefix,
                    on_events: vec![
                        "awaiting_approval".into(),
                        "needs_input".into(),
                        "completed".into(),
                        "merged".into(),
                        "failed".into(),
                    ],
                };
                match notify::save_notify_config(&cfg) {
                    Ok(p) => {
                        println!(
                            "Saved email trigger hook -> {} (enabled=true, {} -> {} via {}:{})",
                            p.display(),
                            cfg.from_email,
                            cfg.to_email,
                            cfg.smtp_host,
                            cfg.smtp_port
                        );
                        println!("Run `wb notify test` to send a live test email.");
                    }
                    Err(e) => {
                        eprintln!("Failed saving notify config: {e}");
                        std::process::exit(1);
                    }
                }
            }
            NotifyAction::Status => {
                if let Some(cfg) = notify::load_notify_config() {
                    println!(
                        "Email trigger hook ({}):",
                        notify::notify_config_path().display()
                    );
                    println!("  Enabled : {}", cfg.enabled);
                    println!("  SMTP    : {}:{}", cfg.smtp_host, cfg.smtp_port);
                    println!("  From    : {}", cfg.from_email);
                    println!("  To      : {}", cfg.to_email);
                    println!(
                        "  Auth    : {}",
                        if !cfg.password_file.is_empty() {
                            format!("password_file ({})", cfg.password_file)
                        } else {
                            format!("vault ({})", cfg.vault_key)
                        }
                    );
                    println!("  Events  : {}", cfg.on_events.join(", "));
                } else {
                    println!("No email trigger hook configured. Run `wb notify setup --from ... --to ... --password-file ...`.");
                }
            }
            NotifyAction::Test { subject, message } => {
                let Some(cfg) = notify::load_notify_config() else {
                    eprintln!("No notify config found. Run `wb notify setup` first.");
                    std::process::exit(1);
                };
                let full_subject = format!("{} {}", cfg.subject_prefix, subject);
                let body = format!(
                    "{message}\n\nHost: {}\nTime: {}\nCommands:\n  wb inbox\n  wb list\n  wb attach\n",
                    describe_memory_banner(),
                    chrono::Utc::now().to_rfc3339()
                );
                match notify::send_smtp_email(&cfg, &full_subject, &body) {
                    Ok(()) => println!(
                        "✓ Sent live test email: {} -> {} (subject: `{full_subject}`)",
                        cfg.from_email, cfg.to_email
                    ),
                    Err(e) => {
                        eprintln!("Email send failed: {e}");
                        std::process::exit(1);
                    }
                }
            }
            NotifyAction::Digest { subject } => {
                let Some(cfg) = notify::load_notify_config() else {
                    eprintln!("No notify config found. Run `wb notify setup` first.");
                    std::process::exit(1);
                };
                let db = RegistryDb::open_default().expect("registry open");
                let _ = db.reconcile_stale_running();
                let all = db.list(50).unwrap_or_default();
                let active: Vec<_> = all
                    .iter()
                    .filter(|r| {
                        matches!(
                            r.status.as_str(),
                            "running" | "awaiting_approval" | "needs_input" | "paused" | "queued"
                        )
                    })
                    .collect();
                let waiting_cnt = active
                    .iter()
                    .filter(|r| matches!(r.status.as_str(), "awaiting_approval" | "needs_input"))
                    .count();
                let running_cnt = active.iter().filter(|r| r.status == "running").count();

                let mut body = format!(
                    "Workbench CLI Consolidated Work Report\n\
                     Host    : {}\n\
                     Summary : {} awaiting your answer | {} currently running\n\
                     ============================================================\n\n",
                    describe_memory_banner(),
                    waiting_cnt,
                    running_cnt
                );
                let mut html_cards = String::new();
                if active.is_empty() {
                    body.push_str("No active or waiting instances right now.\n");
                    html_cards.push_str("<p style=\"color:#475569;\">No active or waiting instances right now.</p>");
                } else {
                    for (i, r) in active.iter().enumerate() {
                        let short = short_suffix(&r.instance_id);
                        let cp = serde_json::from_str::<CheckpointData>(&r.checkpoint_json).ok();
                        let raw_plan = cp
                            .as_ref()
                            .map(|c| c.plan_text.clone())
                            .unwrap_or_else(|| r.bubble.clone());
                        let tldr = notify::extract_quick_tldr(&raw_plan);
                        let tldr_str = if tldr.is_empty() {
                            raw_plan.chars().take(240).collect()
                        } else {
                            tldr.iter().map(|b| format!("• {b}")).collect::<Vec<_>>().join("\n")
                        };
                        let title: String = r
                            .task
                            .split(']')
                            .next()
                            .map(|s| s.trim_start_matches('[').trim())
                            .filter(|s| !s.is_empty() && s.len() <= 60)
                            .unwrap_or(&r.task)
                            .chars()
                            .take(65)
                            .collect();
                        let estimate = estimate_label(r.cost_usd);
                        body.push_str(&format!(
                            "[{}] {} ({short}) | {} | {} | {estimate}\n{}\nQuick: `wb approve {short} --bg` | `wb attach {short}`\n\n",
                            i + 1,
                            title,
                            r.harness,
                            r.status.to_uppercase(),
                            tldr_str
                        ));
                        let (pbg, pfg) = if matches!(r.status.as_str(), "awaiting_approval" | "needs_input") {
                            ("#fef3c7", "#92400e")
                        } else {
                            ("#e0f2fe", "#075985")
                        };
                        let bullets_html: String = if tldr.is_empty() {
                            format!("<p style=\"margin:6px 0;color:#334155;font-size:13px;\">{}</p>", raw_plan.chars().take(220).collect::<String>().replace('<', "&lt;"))
                        } else {
                            format!(
                                "<ul style=\"margin:6px 0 8px;padding-left:18px;font-size:13px;color:#1e293b;\">{}</ul>",
                                tldr.iter().map(|b| format!("<li style=\"margin:3px 0;\">{}</li>", b.replace('<', "&lt;"))).collect::<String>()
                            )
                        };
                        html_cards.push_str(&format!(
                            "<div style=\"border:1px solid #e2e8f0;border-radius:10px;padding:14px 16px;margin:12px 0;background:#ffffff;\">\
                             <div><span style=\"background:{pbg};color:{pfg};font-weight:700;font-size:11px;padding:2px 8px;border-radius:999px;\">{}</span> \
                             <span style=\"font-size:12px;color:#64748b;margin-left:6px;\"><code>{short}</code> · {} · {estimate}</span></div>\
                             <div style=\"font-size:15px;font-weight:700;color:#0f172a;margin-top:6px;\">[{}] {}</div>\
                             {bullets_html}\
                             <div style=\"font-size:12px;color:#0369a1;\">Terminal: <code>wb approve {short} --bg</code> · <code>wb attach {short}</code> · <code>wb reject {short}</code></div>\
                             </div>",
                            r.status.to_uppercase(),
                            r.harness,
                            i + 1,
                            title.replace('<', "&lt;")
                        ));
                    }
                }
                let html_digest = format!(
                    "<!doctype html><html><body style=\"margin:0;padding:16px;background:#f1f5f9;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;\">\
                     <div style=\"max-width:680px;margin:0 auto;\">\
                       <div style=\"background:#0f172a;color:#f8fafc;padding:16px 20px;border-radius:12px;margin-bottom:14px;\">\
                         <div style=\"font-size:16px;font-weight:700;\">Workbench CLI Work Report</div>\
                         <div style=\"font-size:13px;color:#94a3b8;margin-top:4px;\">{waiting_cnt} awaiting your answer · {running_cnt} running · {}</div>\
                       </div>\
                       {html_cards}\
                     </div></body></html>",
                    describe_memory_banner().replace('<', "&lt;")
                );
                let full_subject = format!(
                    "{} {} ({} waiting, {} running)",
                    cfg.subject_prefix, subject, waiting_cnt, running_cnt
                );
                match notify::send_smtp_multipart(&cfg, &full_subject, &body, Some(&html_digest)) {
                    Ok(()) => println!(
                        "✓ Sent consolidated work report email: {} -> {} ({} waiting, {} running)",
                        cfg.from_email, cfg.to_email, waiting_cnt, running_cnt
                    ),
                    Err(e) => {
                        eprintln!("Digest email failed: {e}");
                        std::process::exit(1);
                    }
                }
            }
            NotifyAction::Poll => {
                if let Err(e) = process_inbound_email_replies() {
                    eprintln!("wb notify poll failed: {e}");
                    std::process::exit(1);
                }
            }
            NotifyAction::Listen { interval, bg } => {
                if bg {
                    let fwd = vec![
                        "notify".into(),
                        "listen".into(),
                        "--interval".into(),
                        interval.to_string(),
                    ];
                    match spawn_detached_self(&fwd) {
                        Ok(pid) => println!(
                            "✓ Detached Gmail IMAP reply listener started (pid={pid}, polling every {interval}s)."
                        ),
                        Err(e) => {
                            eprintln!("Failed starting IMAP listener daemon: {e}");
                            std::process::exit(1);
                        }
                    }
                    return;
                }
                println!("Listening for email replies via IMAP every {interval}s (Ctrl+C to stop)...");
                loop {
                    if let Err(e) = process_inbound_email_replies() {
                        eprintln!("[IMAP] Poll error: {e}");
                    }
                    std::thread::sleep(Duration::from_secs(interval.max(10)));
                }
            }
            NotifyAction::Disable => {
                if let Some(mut cfg) = notify::load_notify_config() {
                    cfg.enabled = false;
                    let _ = notify::save_notify_config(&cfg);
                    println!("Disabled email trigger hook.");
                } else {
                    println!("No email trigger hook configured.");
                }
            }
        },
        Some(Commands::Auth { provider, key }) => {
            let k = key.or_else(|| env::var("OPENROUTER_API_KEY").ok()).unwrap_or_default();
            if k.trim().is_empty() {
                eprintln!("Pass --key <value> or set OPENROUTER_API_KEY.");
                std::process::exit(2);
            }
            let secret_name = match provider.to_lowercase().as_str() {
                "openrouter" => "openrouter_api_key".to_string(),
                other => format!("{other}_api_key"),
            };
            match save_secret(&secret_name, &k) {
                Ok(p) => println!("Saved `{secret_name}` securely to {} (owner-only).", p.display()),
                Err(e) => {
                    eprintln!("Failed saving secret: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some(Commands::Skills { action }) => match action {
            SkillsAction::List { json: as_json } => {
                let all = skills::list_skills();
                if as_json {
                    println!("{}", serde_json::to_string_pretty(&all).unwrap_or_default());
                } else {
                    println!("Curated coding-run skills ({}):", all.len());
                    for s in all {
                        println!("  {:<16} {}", s.id, s.summary);
                    }
                }
            }
            SkillsAction::Show { name, json: as_json } => match skills::find_skill(&name) {
                Some(s) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&s).unwrap_or_default());
                    } else {
                        println!("{} — {}", s.id, s.title);
                        println!("Summary: {}", s.summary);
                        println!("\nGuidance:\n{}", s.guidance);
                    }
                }
                None => {
                    let valid: Vec<&str> = skills::list_skills().iter().map(|s| s.id).collect();
                    let msg = format!(
                        "unknown skill `{}`; available skills: {}",
                        name.trim(),
                        valid.join(", ")
                    );
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&json!({"error": msg})).unwrap_or_default());
                    } else {
                        eprintln!("wb skills show failed: {msg}");
                    }
                    std::process::exit(1);
                }
            },
        },
        Some(Commands::Trust { action }) => match action {
            TrustAction::List { json: as_json } => match trust::list_trusted() {
                Ok(records) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&records).unwrap_or_default());
                    } else if records.is_empty() {
                        println!("No trusted folders recorded.");
                    } else {
                        println!("Trusted folders ({}):", records.len());
                        for r in records {
                            match &r.note {
                                Some(n) => println!("  {}  ({})  [{}]", r.path, n, r.trusted_at),
                                None => println!("  {}  [{}]", r.path, r.trusted_at),
                            }
                        }
                    }
                }
                Err(e) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                    } else {
                        eprintln!("wb trust list failed: {e}");
                    }
                    std::process::exit(1);
                }
            },
            TrustAction::Add { path, note, json: as_json } => {
                match trust::trust_folder(&path, note.as_deref()) {
                    Ok(rec) => {
                        if as_json {
                            println!("{}", serde_json::to_string_pretty(&rec).unwrap_or_default());
                        } else {
                            println!("Trusted folder: {}", rec.path);
                        }
                    }
                    Err(e) => {
                        if as_json {
                            println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                        } else {
                            eprintln!("wb trust add failed: {e}");
                        }
                        std::process::exit(1);
                    }
                }
            }
            TrustAction::Remove { path, json: as_json } => match trust::revoke_folder(&path) {
                Ok(removed) => {
                    let norm = trust::normalize_folder_path(&path);
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&json!({
                                "path": norm,
                                "removed": removed
                            }))
                            .unwrap_or_default()
                        );
                    } else if removed {
                        println!("Revoked trust for folder: {norm}");
                    } else {
                        println!("Folder was not in the trust list: {norm}");
                    }
                }
                Err(e) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                    } else {
                        eprintln!("wb trust remove failed: {e}");
                    }
                    std::process::exit(1);
                }
            },
        },
        Some(Commands::Launch {
            repo,
            profile,
            model,
            plugins,
            trust: record_trust,
            dry_run,
            json: as_json,
        }) => {
            let req = launch::LaunchRequest {
                repo,
                profile,
                model,
                plugins,
                trust: record_trust,
                dry_run,
            };
            let plan = match launch::plan_launch(&req) {
                Ok(p) => p,
                Err(e) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                    } else {
                        eprintln!("wb launch failed: {e}");
                    }
                    std::process::exit(1);
                }
            };
            match launch::execute_launch(&plan, as_json) {
                Ok(res) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&res).unwrap_or_default());
                    } else if res.plan.dry_run {
                        println!("Launch dry-run (no agent spawned):");
                        println!("  Repo    : {}", res.plan.repo);
                        println!("  Profile : {}", res.plan.profile);
                        println!("  Command : {} {}", res.plan.binary, res.plan.args.join(" "));
                        println!(
                            "  Model   : {}",
                            res.plan.model.as_deref().unwrap_or("(default)")
                        );
                        println!(
                            "  Trust   : {}",
                            if res.plan.trust_recorded {
                                "trusted (recorded now)"
                            } else {
                                "trusted"
                            }
                        );
                        if res.plan.plugin_handoff.plugins.is_empty() {
                            println!("  Plugins : (none)");
                        } else {
                            let ids: Vec<&str> = res
                                .plan
                                .plugin_handoff
                                .plugins
                                .iter()
                                .map(|p| p.id.as_str())
                                .collect();
                            println!("  Plugins : {}", ids.join(", "));
                            if let Some(file) = &res.plan.plugin_handoff.handoff_file {
                                println!("  Handoff : {file}");
                            }
                        }
                    }
                    if let Some(code) = res.exit_code {
                        if code != 0 {
                            std::process::exit(code);
                        }
                    }
                }
                Err(e) => {
                    if as_json {
                        println!("{}", serde_json::to_string_pretty(&json!({"error": e})).unwrap_or_default());
                    } else {
                        eprintln!("wb launch failed: {e}");
                    }
                    std::process::exit(1);
                }
            }
        }
        Some(Commands::Order(a)) => {
            let cmd = match a.action {
                Some(action) => eva_control::OrderCommand::from_action(action),
                None => eva_control::OrderCommand::from_args(a.order),
            };
            run_eva_control(a.json, |eva, io| eva_control::run_order(eva, cmd, eva_control::Prog::Wb, io));
        }
        Some(Commands::Route { args, json: as_json }) => {
            run_eva_control(as_json, |eva, io| eva_control::run_route(eva, args, eva_control::Prog::Wb, started_by_eva, io));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_run_exit_code_reflects_run_outcome() {
        for ok in ["completed", "merged", "awaiting_approval", "needs_input"] {
            assert_eq!(run_exit_code(ok), 0, "expected exit 0 for `{ok}`");
        }
        for bad in ["failed", "stopped", "blocked", "rejected", "unknown"] {
            assert_eq!(run_exit_code(bad), 1, "expected exit 1 for `{bad}`");
        }
    }

    #[test]
    fn report_estimates_distinguish_missing_and_subcent_prices_in_text_and_html() {
        for (price, expected) in [
            (0.0, "Estimated cost unavailable"),
            (f64::NAN, "Estimated cost unavailable"),
            (-0.01, "Estimated cost unavailable"),
            (0.000001, "Estimated cost under $0.0001"),
            (0.0003, "Estimated cost $0.0003"),
        ] {
            let label = estimate_label(price);
            assert_eq!(label, expected);
            assert!(notify::markdown_to_clean_html(&label).contains(expected));
        }
    }

    #[test]
    fn demo_populates_four_harnesses() {
        let mut app = App::new(PathBuf::from("nonexistent.db"), None, true);
        app.demo_mode = true;
        app.populate_demo();
        assert_eq!(app.visible_instances().len(), 4);
        app.filter = state::HistoryFilter::Archived;
        assert_eq!(app.visible_instances().len(), 1);
        app.filter = state::HistoryFilter::All;
        assert!(app.instances.iter().any(|i| i.harness == "CLAUDE"));
        assert!(app.instances.iter().any(|i| i.harness == "AGY"));
        assert!(app.instances.iter().any(|i| i.harness == "PI+QWEN"));
        assert!(app.instances.iter().any(|i| i.harness == "DEEPSEEK"));
    }

    /// Eva sends a reply as `wb reply <id> [-x] -- <text>`. Everything after `--` is feedback
    /// text, so a reply that starts with `-x` (or any other option) is never read as one.
    #[test]
    fn reply_takes_everything_after_a_double_dash_as_feedback() {
        fn parse(args: &[&str]) -> (String, bool, bool, bool, bool, Vec<String>) {
            let cli = Cli::try_parse_from(args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
            match cli.command {
                Some(Commands::Reply { target, execute, bg, fg, json, feedback, .. }) => (target, execute, bg, fg, json, feedback),
                _ => panic!("{args:?} did not parse as `reply`"),
            }
        }
        let id = "run-20261203-150000-c3d4";
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        // A read-only reply whose text starts with -x: not executed.
        assert_eq!(parse(&["wb", "reply", id, "--", "-x please also update the docs"]), (id.to_string(), false, false, false, false, words(&["-x please also update the docs"])));
        assert_eq!(parse(&["wb", "reply", id, "--", "-x"]), (id.to_string(), false, false, false, false, words(&["-x"])));
        assert_eq!(parse(&["wb", "reply", id, "--", "--execute", "--fg", "--json"]).1, false);
        assert_eq!(parse(&["wb", "reply", id, "--", "--execute", "--fg", "--json"]).5, words(&["--execute", "--fg", "--json"]));
        // Execute is only the -x before the double dash.
        assert_eq!(parse(&["wb", "reply", id, "-x", "--", "-x"]), (id.to_string(), true, false, false, false, words(&["-x"])));
        assert_eq!(parse(&["wb", "reply", id, "--execute", "--", "Yes, go ahead."]), (id.to_string(), true, false, false, false, words(&["Yes, go ahead."])));
        // Without the double dash the old forms still work.
        assert_eq!(parse(&["wb", "reply", id, "looks", "good"]), (id.to_string(), false, false, false, false, words(&["looks", "good"])));
        assert_eq!(parse(&["wb", "reply", id, "-x", "go", "ahead"]).1, true);
        // A reply needs some text.
        assert!(Cli::try_parse_from(["wb", "reply", id, "--"]).is_err());
    }

    #[test]
    fn headless_renders_all_tabs() {
        let mut app = App::new(PathBuf::from("nonexistent.db"), None, true);
        app.demo_mode = true;
        app.populate_demo();
        for tab in 0..5 {
            app.tab = tab;
            let backend = TestBackend::new(140, 38);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| draw_ui(f, &app)).unwrap();
        }
    }

    #[test]
    fn resolves_task_from_file_or_inline_text() {
        let tmp = env::temp_dir().join(format!("wb-task-file-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&tmp).unwrap();
        let spec = tmp.join("req.md");
        fs::write(&spec, "# Feature\nAdd rate limiting to login endpoint.\n").unwrap();

        let (inline, f1) = resolve_task_input("Fix button alignment", &tmp).unwrap();
        assert_eq!(inline, "Fix button alignment");
        assert!(f1.is_none());

        let (from_at, f2) = resolve_task_input("@req.md", &tmp).unwrap();
        assert!(from_at.contains("Add rate limiting"));
        assert!(f2.is_some());

        let (from_path, f3) = resolve_task_input(&spec.to_string_lossy(), &tmp).unwrap();
        assert!(from_path.contains("Add rate limiting"));
        assert!(f3.is_some());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn explain_loop_checkpoint_and_resume_replay() {
        env::set_var("WB_DISABLE_GLOBAL_REGISTRY", "0");
        let tmp = env::temp_dir().join(format!("wb-rs-test-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&tmp).unwrap();
        let _ = std::process::Command::new("git")
            .args(["init", "-b", "main", &tmp.to_string_lossy()])
            .output();
        let _ = std::process::Command::new("git")
            .args(["-C", &tmp.to_string_lossy(), "config", "user.name", "wb-test"])
            .output();
        let _ = std::process::Command::new("git")
            .args(["-C", &tmp.to_string_lossy(), "config", "user.email", "wb@test.local"])
            .output();
        fs::write(tmp.join("README.md"), "# Test\n").unwrap();
        let _ = std::process::Command::new("git")
            .args(["-C", &tmp.to_string_lossy(), "add", "-A"])
            .output();
        let _ = std::process::Command::new("git")
            .args(["-C", &tmp.to_string_lossy(), "commit", "-m", "init"])
            .output();

        let sum = run_factory(RunConfig {
            safety: Default::default(),
            task: "Verify explain-loop checkpoint".into(),
            repo_path: tmp.clone(),
            workflow: "explain-loop".into(),
            profile: "replay".into(),
            plan_profile: None,
            review_profile: None,
            mode: "default".into(),
            policy: "default".into(),
            policy_file: None,
            arch_file: None,
            model_override: String::new(),
            effort: String::new(),
            local_url: String::new(),
            claude_config_dir: String::new(),
            min_free_ram_gb: 0.05,
            notify_cmd: None,
            keep_worktree: false,
            merge_on_approve: false,
            timeout_secs: 30,
            verify_cmd: None,
            max_loops: 1,
            critic: false,
            critic_loops: 2,
            reviewers: false,
            strict_review: false,
            negative_test: false,
            test_file_patterns: Vec::new(),
            protect_patterns: Vec::new(),
            forbid_command_patterns: Vec::new(),
            merge_into: None,
            allow_main: false,
            max_changed_lines: None,
            max_changed_files: None,
            require_check: false,
            no_lessons: false,
            skills: Vec::new(),
            proof_verify: false,
            proof_require_artifacts: false,
            proof_urls: Vec::new(),
            proof_fresh_verifier: false,
            proof_protected: Vec::new(),
        })
        .unwrap();
        assert_eq!(sum.status, "awaiting_approval");
        assert!(sum.branch.starts_with("wb/run-"), "expected isolated worktree branch, got: {}", sum.branch);

        let rev = resume_run(&sum.run_id, false, false, Some("include edge case")).unwrap();
        assert_eq!(rev.status, "awaiting_approval");

        let done = resume_run_with_opts(
            &sum.run_id,
            true,
            false,
            None,
            ResumeOpts {
                profile_override: Some("replay".into()),
                timeout_override: Some(60),
                verify_cmd_override: None,
                max_loops_override: Some(2),
                recheck_only: false,
            },
        )
        .unwrap();
        assert_eq!(done.status, "completed");

        // Clean up our test record & temp repo
        if let Ok(db) = RegistryDb::open_default() {
            let _ = db.delete(&sum.run_id);
        }
        let _ = fs::remove_dir_all(&tmp);
    }
}

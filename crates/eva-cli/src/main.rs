//! Unified `eva` command-line interface over `eva-doctor`, `eva-endpoints`,
//! `eva-hardware`, `eva-catalog`, `eva-recommend`, `eva-machines`, and `eva-harness`.
#![forbid(unsafe_code)]

mod connect_cmd;
mod daemon_client;
mod engines_cmd;
mod factory_cmd;
mod freehand_cmd;
mod vendor_mcp;
mod harness_cmd;
mod history_cmd;
mod import_cmd;
mod kits_cmd;
mod lanes_cmd;
mod level_cmd;
mod look_cmd;
mod machines_cmd;
mod browser_mcp;
mod mcp_cmd;
mod models_cmd;
mod open_cmd;
mod packs_cmd;
mod phone_cmd;
mod plugin_bridge;
mod plugins_cmd;
mod preset_cmd;
mod program_lookup;
mod project_cmd;
mod route_cmd;
mod routines_cmd;
mod serve_cmd;
mod service_cmd;
mod settings_cmd;
mod setup_cmd;
mod shortcut_cmd;
mod templates_cmd;
mod today_cmd;
mod try_cmd;
mod update_cmd;
mod work_cmd;

use std::env;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use eva_catalog::{CatalogMeta, EngineArgsPolicy, Status as CatalogStatus};
use eva_doctor::{
    check_google_signin, check_lane_key, Counts as DoctorCounts, LaneKeySource, LaneKeySpec,
    Row as DoctorRow, Status as DoctorStatus,
};
use eva_endpoints::{AuthState, DescribedEndpoint, ModelInfo};
use eva_hardware::{
    Backend as HardwareBackend, GpuSource, GpuVendor as HardwareGpuVendor, WorkingSetSource,
};
use eva_machines::{LastCheck, Machines, RemoteOs, SystemHost};
use eva_recommend::{Backend, CatalogEntry, Fit, Hardware, MemoryKind, Recommendation};
use harness_cmd::HarnessCommonArgs;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const DEFAULT_RAM_GIB: f64 = 16.0;
pub(crate) const ENDPOINT_KEY_ENV: &str = "EVA_ENDPOINT_KEY";

struct HelpCommandEntry {
    name: &'static str,
    summary: &'static str,
}

struct HelpCommandGroup {
    heading: &'static str,
    commands: &'static [HelpCommandEntry],
}

const COMMAND_GROUPS: &[HelpCommandGroup] = &[
    HelpCommandGroup {
        heading: "Chat (start here):",
        commands: &[
            HelpCommandEntry {
                name: "chat",
                summary: "Start an interactive chat with Eva",
            },
            HelpCommandEntry {
                name: "today",
                summary: "Check pending requests, live sessions, recent runs, proofs, and routines",
            },
            HelpCommandEntry {
                name: "try",
                summary: "Try Eva locally with fresh data and no installation",
            },
            HelpCommandEntry {
                name: "setup",
                summary: "Set up Eva on this computer, remove it, or copy the sign-in token",
            },
            HelpCommandEntry {
                name: "open",
                summary: "Open Eva's web interface in your default browser",
            },
            HelpCommandEntry {
                name: "phone",
                summary: "Connect the iPhone app to this computer",
            },
            HelpCommandEntry {
                name: "connect",
                summary: "Connect a browser on another computer",
            },
            HelpCommandEntry {
                name: "doctor",
                summary: "Run health checks on this computer",
            },
            HelpCommandEntry {
                name: "level",
                summary: "Show or change how much Eva may do on this computer without asking",
            },
            HelpCommandEntry {
                name: "templates",
                summary: "Browse starter templates for chat, work, and code factories",
            },
        ],
    },
    HelpCommandGroup {
        heading: "More (work and automation):",
        commands: &[
            HelpCommandEntry {
                name: "work",
                summary: "See active work sessions and start a new one in a project",
            },
            HelpCommandEntry {
                name: "accounts",
                summary: "Manage local agent sign-ins for Chat and Work",
            },
            HelpCommandEntry {
                name: "session",
                summary: "Inspect, attach to, steer, or answer a live work session",
            },
            HelpCommandEntry {
                name: "preset",
                summary: "List or add model presets, export or import your setup",
            },
            HelpCommandEntry {
                name: "packs",
                summary: "List, inspect, plan, set up, or remove use-case packs",
            },
            HelpCommandEntry {
                name: "plugins",
                summary: "List plugin services and manage saved accounts",
            },
            HelpCommandEntry {
                name: "freehand",
                summary: "Set up or check Microsoft FreeHand skills, safety hooks, and Eva tools",
            },
            HelpCommandEntry {
                name: "mcp",
                summary: "Serve Eva workspace tools and connected plugins over MCP",
            },
            HelpCommandEntry {
                name: "project",
                summary: "Add folders as projects that chats belong to; list, switch off, or remove them",
            },
            HelpCommandEntry {
                name: "routines",
                summary: "List, add, run, enable, disable, or remove scheduled routines",
            },
            HelpCommandEntry {
                name: "route",
                summary: "Show or change who does the work for new runs, and Eva's first pick",
            },
            HelpCommandEntry {
                name: "run",
                summary: "Run a single task with a worker",
            },
            HelpCommandEntry {
                name: "factory",
                summary: "Manage saved code factories and run tasks through wb",
            },
            HelpCommandEntry {
                name: "machines",
                summary: "Manage saved remote machines over SSH",
            },
            HelpCommandEntry {
                name: "look",
                summary: "Inspect a code folder read-only and propose how to check changes",
            },
            HelpCommandEntry {
                name: "kits",
                summary: "List, suggest, inspect, and plan starter kits for a project folder",
            },
            HelpCommandEntry {
                name: "sessions",
                summary: "List saved chat and worker sessions",
            },
            HelpCommandEntry {
                name: "history",
                summary: "Read earlier sessions kept by other agent tools on this computer",
            },
            HelpCommandEntry {
                name: "import",
                summary: "Import earlier conversations from ChatGPT or Claude data exports",
            },
        ],
    },
    HelpCommandGroup {
        heading: "Build (tune and manage):",
        commands: &[
            HelpCommandEntry {
                name: "lanes",
                summary: "List, add, enable, disable, reorder, or remove models; change the order Eva uses now",
            },
            HelpCommandEntry {
                name: "serve",
                summary: "Start, inspect, read logs for, or stop a local model server",
            },
            HelpCommandEntry {
                name: "service",
                summary: "Start, stop, restart, or inspect Eva's background service",
            },
            HelpCommandEntry {
                name: "settings",
                summary: "Show, set, or unset Eva's model and provider settings",
            },
            HelpCommandEntry {
                name: "models",
                summary: "List models in the built-in catalog, or fetch one to disk",
            },
            HelpCommandEntry {
                name: "endpoints",
                summary: "Find running model servers on this computer, or check one address",
            },
            HelpCommandEntry {
                name: "recommend",
                summary: "Recommend what local model this computer can run",
            },
            HelpCommandEntry {
                name: "engines",
                summary: "Inspect, plan, install, or check updates for local model engines",
            },
            HelpCommandEntry {
                name: "hardware",
                summary: "Show this computer's processor, memory, and GPUs",
            },
            HelpCommandEntry {
                name: "update",
                summary: "Check installed version, install mode, and safe upgrade instructions",
            },
            HelpCommandEntry {
                name: "shortcut",
                summary: "Create, preview, or remove a desktop shortcut for Eva",
            },
            HelpCommandEntry {
                name: "hook",
                summary: "Run fast safety checks for coding agent tool calls",
            },
            HelpCommandEntry {
                name: "version",
                summary: "Print the version of eva",
            },
            HelpCommandEntry {
                name: "help",
                summary: "Print this message or the help of the given subcommand(s)",
            },
        ],
    },
];

const GROUPED_COMMANDS_HELP: &str = "\
Chat (start here):
  chat        Start an interactive chat with Eva
  today       Check pending requests, live sessions, recent runs, proofs, and routines
  try         Try Eva locally with fresh data and no installation
  setup       Set up Eva on this computer, remove it, or copy the sign-in token
  open        Open Eva's web interface in your default browser
  phone       Connect the iPhone app to this computer
  connect     Connect a browser on another computer
  doctor      Run health checks on this computer
  level       Show or change how much Eva may do on this computer without asking
  templates   Browse starter templates for chat, work, and code factories

More (work and automation):
  work        See active work sessions and start a new one in a project
  accounts    Manage local agent sign-ins for Chat and Work
  session     Inspect, attach to, steer, or answer a live work session
  preset      List or add model presets, export or import your setup
  packs       List, inspect, plan, set up, or remove use-case packs
  plugins     List plugin services and manage saved accounts
  freehand    Set up or check Microsoft FreeHand skills, safety hooks, and Eva tools
  mcp         Serve Eva workspace tools and connected plugins over MCP
  project     Add folders as projects that chats belong to; list, switch off, or remove them
  routines    List, add, run, enable, disable, or remove scheduled routines
  route       Show or change who does the work for new runs, and Eva's first pick
  run         Run a single task with a worker
  factory     Manage saved code factories and run tasks through wb
  machines    Manage saved remote machines over SSH
  look        Inspect a code folder read-only and propose how to check changes
  kits        List, suggest, inspect, and plan starter kits for a project folder
  sessions    List saved chat and worker sessions
  history     Read earlier sessions kept by other agent tools on this computer
  import      Import earlier conversations from ChatGPT or Claude data exports

Build (tune and manage):
  lanes       List, add, enable, disable, reorder, or remove models; change the order Eva uses now
  serve       Start, inspect, read logs for, or stop a local model server
  service     Start, stop, restart, or inspect Eva's background service
  settings    Show, set, or unset Eva's model and provider settings
  models      List models in the built-in catalog, or fetch one to disk
  endpoints   Find running model servers on this computer, or check one address
  recommend   Recommend what local model this computer can run
  engines     Inspect, plan, install, or check updates for local model engines
  hardware    Show this computer's processor, memory, and GPUs
  update      Check installed version, install mode, and safe upgrade instructions
  shortcut    Create, preview, or remove a desktop shortcut for Eva
  hook        Run fast safety checks for coding agent tool calls
  version     Print the version of eva
  help        Print this message or the help of the given subcommand(s)

Run 'eva help all' for the complete command reference.";

#[derive(Parser)]
#[command(
    name = "eva",
    about = "Eva is a local-first personal AI assistant that runs models on your computer or remote machines.",
    version,
    help_template = "{before-help}{about-with-newline}\n{usage-heading} {usage}{after-help}\n\nOptions:\n{options}",
    after_help = GROUPED_COMMANDS_HELP
)]
pub(crate) struct Cli {
    /// Print one JSON document and nothing else.
    #[arg(long, global = true)]
    json: bool,

    /// Disable fixed-place external program lookups (used by tests).
    #[arg(long, global = true, hide = true)]
    no_fixed_program_paths: bool,

    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Try Eva locally with fresh data and no installation. Press Ctrl+C to stop.
    Try(try_cmd::TryArgs),

    /// Set up Eva on this computer, remove it, or copy the sign-in token.
    Setup(setup_cmd::SetupArgs),

    /// List, inspect, plan, set up, or remove use-case packs.
    Packs {
        #[command(subcommand)]
        action: Option<packs_cmd::PacksAction>,
    },

    /// Start, stop, restart, or inspect Eva's background service.
    Service(service_cmd::ServiceArgs),

    /// Open Eva's web interface in your default browser.
    Open(open_cmd::OpenArgs),

    /// Connect the iPhone app to this computer: show a code to scan, then wait for the phone.
    Phone(phone_cmd::PhoneArgs),

    /// Connect a browser on another computer: show a one-time link, then wait for the browser.
    Connect(connect_cmd::ConnectArgs),

    /// Show or change who does the work for new runs, and Eva's first pick.
    Route(eva_control::RouteArgs),

    /// Show or change how much Eva may do on this computer without asking (safe, balanced, turbo).
    Level(level_cmd::LevelArgs),

    /// Run health checks on this machine.
    Doctor {
        /// Check groups to run; all of them when omitted.
        ids: Vec<String>,

        /// Also run active checks that may prompt for permission.
        #[arg(long)]
        active: bool,
    },

    /// Show this machine's processor, memory, and GPUs.
    Hardware,

    /// Inspect, plan, install, or check updates for local model engines.
    Engines {
        #[command(subcommand)]
        action: Option<engines_cmd::EnginesAction>,
    },
    /// Manage saved code factories and run tasks through wb.
    Factory {
        #[command(subcommand)]
        action: Option<factory_cmd::FactoryAction>,
    },

    /// Import earlier conversations from ChatGPT or Claude data exports.
    Import {
        #[command(subcommand)]
        action: import_cmd::ImportAction,
    },

    /// List models in the built-in catalog, or fetch one to disk.
    Models {
        /// Folder where downloaded model files are stored.
        #[arg(long)]
        library: Option<PathBuf>,

        /// Path to a custom model catalog JSON file.
        #[arg(long)]
        catalog: Option<PathBuf>,

        #[command(subcommand)]
        action: Option<models_cmd::ModelsAction>,
    },

    /// Start, inspect, read logs for, or stop a local model server.
    Serve(serve_cmd::ServeArgs),

    /// List, add, enable, disable, reorder, or remove models; change the order Eva uses now.
    Lanes {
        #[command(subcommand)]
        action: Option<lanes_cmd::LanesAction>,
    },

    /// List, suggest, inspect, and plan starter kits for a project folder.
    Kits {
        #[command(subcommand)]
        action: Option<kits_cmd::KitsAction>,
    },
    /// Browse starter templates for chat, work, and code factories.
    Templates {
        #[command(subcommand)]
        action: Option<templates_cmd::TemplatesAction>,
    },

    /// List plugin services and manage saved accounts.
    Plugins {
        #[command(subcommand)]
        action: Option<plugins_cmd::PluginsAction>,
    },

    /// Set up or check Microsoft FreeHand skills, safety hooks, and Eva tools.
    Freehand {
        #[command(subcommand)]
        action: freehand_cmd::FreehandAction,
    },

    /// Serve Eva workspace tools and connected plugins over MCP.
    Mcp {
        #[command(subcommand)]
        action: mcp_cmd::McpAction,
    },

    /// Run fast safety checks for coding agent tool calls.
    Hook {
        #[command(subcommand)]
        action: freehand_cmd::HookAction,
    },

    /// Read earlier sessions kept by other agent tools on this computer.
    History {
        /// Project folder to list sessions for (defaults to the current folder).
        folder: Option<PathBuf>,

        /// Filter by agent tool name (for example: OMP, Pi, "Claude Code", Codex, opencode).
        #[arg(long)]
        harness: Option<String>,

        /// Maximum number of sessions to show.
        #[arg(long)]
        limit: Option<usize>,

        #[command(subcommand)]
        action: Option<history_cmd::HistoryAction>,
    },

    /// Manage saved remote machines over SSH.
    Machines {
        #[command(subcommand)]
        action: Option<MachinesAction>,
    },

    /// Find running model servers on this machine, or check one address.
    #[command(
        after_help = "Environment:\n  EVA_ENDPOINT_KEY  API key sent when checking an address that requires one."
    )]
    Endpoints {
        /// Server address to check instead of scanning loopback ports.
        address: Option<String>,

        /// Loopback port to skip during the local scan.
        #[arg(long)]
        skip_port: Option<u16>,
    },

    /// Recommend what local model this machine can run.
    Recommend {
        /// Installed system memory in GiB.
        #[arg(long)]
        ram_gib: Option<f64>,

        /// Dedicated GPU memory (VRAM) in GiB.
        #[arg(long)]
        vram_gib: Option<f64>,

        /// Execution backend (cuda, vulkan, metal, cpu).
        #[arg(long, value_enum)]
        backend: Option<BackendArg>,

        /// Currently free GPU memory in GiB.
        #[arg(long)]
        free_vram_gib: Option<f64>,

        /// Metal working-set limit in GiB (Apple Silicon).
        #[arg(long)]
        working_set_gib: Option<f64>,

        /// GPU vendor name (for example: nvidia, amd, apple).
        #[arg(long)]
        gpu_vendor: Option<String>,

        /// Limit recommendations to these engines (may be repeated).
        #[arg(long = "engine")]
        engines: Vec<String>,

        /// Path to a JSON file containing model catalog entries.
        #[arg(long)]
        catalog: Option<PathBuf>,
    },

    /// Run a single task with a worker.
    #[command(
        after_help = "Environment:\n  EVA_ENDPOINT_KEY  API key sent when contacting a model server that requires one."
    )]
    Run {
        /// Task for the model to work on.
        task: String,

        #[command(flatten)]
        common: HarnessCommonArgs,
    },

    /// Start an interactive chat with Eva.
    #[command(
        after_help = "Environment:\n  EVA_ENDPOINT_KEY  API key sent when contacting a model server that requires one."
    )]
    Chat {
        #[command(flatten)]
        common: HarnessCommonArgs,
    },

    /// Check pending requests, live sessions, recent runs, proofs, and routines.
    ///
    /// Show counts and suggested commands from the local Eva daemon.
    /// This read-only summary leaves all decisions to you.
    Today,

    /// List, add, run, enable, disable, or remove scheduled routines.
    Routines {
        #[command(subcommand)]
        action: Option<routines_cmd::RoutinesAction>,
    },

    /// See active work sessions and start a new one in a project.
    Work {
        #[command(subcommand)]
        action: Option<work_cmd::WorkAction>,
    },

    /// Manage local agent sign-ins for Chat and Work.
    Accounts {
        #[command(subcommand)]
        action: Option<work_cmd::profiles::Action>,
    },

    /// Inspect, attach to, steer, or answer a live work session.
    Session {
        #[command(subcommand)]
        action: Option<work_cmd::SessionAction>,
    },

    /// List or add model presets, export or import your setup.
    Preset {
        #[command(subcommand)]
        action: Option<preset_cmd::PresetAction>,
    },

    /// Add folders as projects that chats belong to; list, switch off, or remove them.
    Project {
        #[command(subcommand)]
        action: Option<project_cmd::ProjectAction>,
    },

    /// List saved chat and worker sessions.
    Sessions {
        #[command(subcommand)]
        action: Option<harness_cmd::SessionsAction>,
    },

    /// Show, set, or unset Eva's model and provider settings.
    Settings {
        #[command(subcommand)]
        action: settings_cmd::SettingsAction,
    },

    /// Inspect a code folder read-only and propose how to check changes.
    Look(look_cmd::LookArgs),

    /// Check installed version, install mode, and safe upgrade instructions.
    Update(update_cmd::UpdateArgs),

    /// Create, preview, or remove a desktop shortcut for Eva.
    Shortcut(shortcut_cmd::ShortcutArgs),

    /// Print the version of eva.
    Version,
}

#[derive(Subcommand)]
enum MachinesAction {
    /// List saved machines.
    List,

    /// Save a machine under a short name.
    Add {
        /// Short name for this machine.
        name: String,
        /// SSH target such as user@host or an SSH config alias.
        target: String,
        /// Optional SSH port (1 to 65535).
        #[arg(long)]
        port: Option<u16>,
    },

    /// Connect once with ssh and report the machine and key exchange.
    Check {
        /// Saved machine name or target address.
        name: String,
    },

    /// Print the command to accept a machine's host key and pair it over SSH.
    Pair {
        /// Saved machine name or target address.
        name: String,
    },

    /// Turn required post-quantum key exchange on or off for a saved machine.
    RequirePq {
        /// Saved machine name or target address.
        name: String,
        /// Whether post-quantum key exchange is required.
        #[arg(value_enum)]
        state: ToggleArg,
    },

    /// Remove a saved machine and end any Eva-started forwards for it.
    Remove {
        /// Saved machine name or target address.
        name: String,
        /// Remove without asking for confirmation.
        #[arg(long)]
        yes: bool,
    },

    /// Forward a remote model server port to 127.0.0.1 on this computer over SSH.
    Forward {
        /// Saved machine name or target address.
        name: String,
        /// Port on the remote machine to forward (1 to 65535).
        remote_port: u16,
        /// Specific local port on 127.0.0.1 (1024 to 65535); refuses if taken.
        #[arg(long)]
        local_port: Option<u16>,
        /// Print the ssh command line without starting anything.
        #[arg(long)]
        dry_run: bool,
    },

    /// List port forwards started by Eva.
    Forwards,

    /// End a port forward started by Eva for a saved machine.
    Unforward {
        /// Saved machine name or target address.
        name: String,
        /// Remote port of the forward to end (1 to 65535).
        remote_port: u16,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum ToggleArg {
    On,
    Off,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum BackendArg {
    Cuda,
    Vulkan,
    Metal,
    Cpu,
}
impl From<BackendArg> for Backend {
    fn from(value: BackendArg) -> Self {
        match value {
            BackendArg::Cuda => Backend::Cuda,
            BackendArg::Vulkan => Backend::Vulkan,
            BackendArg::Metal => Backend::Metal,
            BackendArg::Cpu => Backend::Cpu,
        }
    }
}

#[derive(Serialize)]
struct DoctorOutput {
    checks: Vec<DoctorRow>,
    counts: DoctorCounts,
    ok: bool,
}

#[derive(Serialize)]
struct RecommendOutput {
    hardware: Hardware,
    detected: Vec<String>,
    given: Vec<String>,
    assumed: Vec<String>,
    catalog_loaded: bool,
    recommendation: Recommendation,
}

#[derive(Serialize)]
struct ModelListItem {
    id: String,
    label: String,
    engine: String,
    download_bytes: u64,
    min_memory_gib: Option<f64>,
    backends: Vec<Backend>,
    status: CatalogStatus,
    installed: bool,
    have_bytes: u64,
    total_bytes: u64,
    model_path: String,
}

#[derive(Serialize)]
struct ModelsOutput {
    library: String,
    meta: CatalogMeta,
    models: Vec<ModelListItem>,
}

#[derive(Serialize)]
struct LastCheckOutput {
    reachable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    kex_algorithm: Option<String>,
    pq_kex: bool,
    kex_plain: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    checked: u64,
    checked_when: String,
}

#[derive(Serialize)]
struct MachineListItem {
    name: String,
    target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    os: Option<RemoteOs>,
    require_pq_kex: bool,
    open_forwards: usize,
    checked: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_check: Option<LastCheckOutput>,
}

#[derive(Serialize)]
struct MachinesListOutput {
    machines: Vec<MachineListItem>,
}

#[derive(Serialize)]
struct MachineAddOutput {
    name: String,
    target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
}

#[derive(Serialize)]
struct MachineRequirePqOutput {
    name: String,
    target: String,
    require_pq_kex: bool,
}

#[derive(Serialize)]
struct MachineCheckOutput {
    name: String,
    target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    info: Value,
    kex_algorithm: Option<String>,
    pq_kex: bool,
    quantum_resistant: bool,
    quantum_summary: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_check: Option<LastCheckOutput>,
}

#[derive(Serialize)]
struct MachinePairOutput {
    name: String,
    target: String,
    command: String,
}
#[derive(Serialize)]
struct VersionOutput<'a> {
    name: &'a str,
    version: &'a str,
    home: String,
    daemon_running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    daemon_version: Option<String>,
}

#[derive(Serialize)]
struct ErrorOutput<'a> {
    error: &'a str,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum CatalogFile {
    List(Vec<CatalogEntry>),
    Wrapped { allowed: Vec<CatalogEntry> },
}

#[derive(Clone, Copy)]
pub(crate) struct Style {
    color: bool,
}

impl Style {
    fn detect(json: bool) -> Self {
        let no_color = env::var_os("NO_COLOR").is_some();
        let color = !json && !no_color && io::stdout().is_terminal();
        Self { color }
    }

    #[cfg(test)]
    pub(crate) fn plain() -> Self {
        Self { color: false }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    pub(crate) fn green(&self, text: &str) -> String {
        self.paint("32", text)
    }

    pub(crate) fn yellow(&self, text: &str) -> String {
        self.paint("33", text)
    }

    pub(crate) fn red(&self, text: &str) -> String {
        self.paint("31", text)
    }

    pub(crate) fn dim(&self, text: &str) -> String {
        self.paint("2", text)
    }
}

fn main() -> ExitCode {
    match run_main() {
        Ok(code) => code,
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(err) => {
            let _ = writeln!(io::stderr(), "Output error: {err}");
            ExitCode::from(1)
        }
    }
}
fn is_help_all_invocation(args: &[String]) -> bool {
    let filtered: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|arg| *arg != "--no-fixed-program-paths")
        .collect();
    filtered.as_slice() == ["help", "all"]
}

fn render_help_all() -> String {
    let cmd = Cli::command();
    let mut aliases_by_name: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for sub in cmd.get_subcommands() {
        let aliases: Vec<String> = sub.get_all_aliases().map(ToOwned::to_owned).collect();
        if !aliases.is_empty() {
            aliases_by_name.insert(sub.get_name().to_string(), aliases);
        }
    }

    let mut out = String::new();
    out.push_str("Eva command reference\n\nUsage: eva [OPTIONS] <COMMAND>\n");
    for group in COMMAND_GROUPS {
        out.push('\n');
        out.push_str(group.heading);
        out.push('\n');
        for entry in group.commands {
            let alias_suffix = aliases_by_name
                .get(entry.name)
                .map(|list| format!(" [aliases: {}]", list.join(", ")))
                .unwrap_or_default();
            out.push_str(&format!(
                "  {:<11} {}{}\n",
                entry.name, entry.summary, alias_suffix
            ));
        }
    }
    out.push_str("\nOptions:\n");
    out.push_str("  --json         Print one JSON document and nothing else\n");
    out.push_str("  -h, --help     Print help\n");
    out.push_str("  -V, --version  Print version\n");
    out
}

fn run_help_all() -> io::Result<ExitCode> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(render_help_all().as_bytes())?;
    Ok(ExitCode::SUCCESS)
}


fn run_main() -> io::Result<ExitCode> {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    if is_help_all_invocation(&raw_args) {
        return run_help_all();
    }
    let cli = Cli::parse();
    if cli.no_fixed_program_paths {
        program_lookup::disable_fixed_paths();
    }
    let style = Style::detect(cli.json);
    // Account changes and trial clipboard access must distinguish the caller from our children.
    let started_by_eva = eva_worklevel::started_by_eva();

    // Everything except the two commands that may raise the safety level marks itself, so whatever
    // it starts (chat commands, workers, checks) cannot raise the level through `eva level`.
    // `eva phone` and `eva connect` do not mark themselves either: they check the mark, because
    // handing a phone or a browser the sign-in token needs a person at the computer. They start
    // nothing. `eva setup --server` checks the mark for the same reason.
    // `eva route` does not mark itself either: it checks the mark, because changing who does the
    // work (for instance away from Antigravity only) needs a person at the computer.
    if !matches!(
        cli.command,
        Command::Level(_)
            | Command::Setup(_)
            | Command::Phone(_)
            | Command::Connect(_)
            | Command::Route(_)
    ) {
        eva_worklevel::mark_started_by_eva();
    }
    match cli.command {
        Command::Try(args) => try_cmd::run_try(args, cli.json, started_by_eva),
        Command::Setup(args) => setup_cmd::run_setup(args, cli.json, &style),
        Command::Packs { action } => packs_cmd::run_packs(action, cli.json, &style),
        Command::Service(args) => service_cmd::run_service(args, cli.json, &style),
        Command::Open(args) => open_cmd::run_open(args, cli.json, &style),
        Command::Phone(args) => phone_cmd::run_phone(args, cli.json),
        Command::Connect(args) => connect_cmd::run_connect(args, cli.json),
        Command::Route(args) => {
            route_cmd::run_route(args, cli.json, eva_worklevel::started_by_eva())
        }
        Command::Doctor { ids, active } => run_doctor(&ids, active, cli.json, &style),
        Command::Level(args) => level_cmd::run_level(args, cli.json, &style),
        Command::Hardware => run_hardware(cli.json, &style),
        Command::Engines { action } => engines_cmd::run_engines(action, cli.json, &style),
        Command::Factory { action } => factory_cmd::run_factory(action, cli.json, &style),
        Command::Import { action } => import_cmd::run_import(action, cli.json, &style),
        Command::Models {
            library,
            catalog,
            action,
        } => match action {
            None => run_models(library.as_deref(), catalog.as_deref(), cli.json, &style),
            Some(sub) => models_cmd::run_models_action(
                sub,
                library.as_deref(),
                catalog.as_deref(),
                cli.json,
                &style,
            ),
        },
        Command::Serve(args) => serve_cmd::run_serve(args, cli.json, &style),
        Command::Kits { action } => kits_cmd::run_kits(action, cli.json, &style),
        Command::Templates { action } => templates_cmd::run_templates(action, cli.json, &style),
        Command::Look(args) => look_cmd::run_look(args, cli.json, &style),
        Command::Plugins { action } => plugins_cmd::run_plugins(action, cli.json, &style),
        Command::Freehand { action } => freehand_cmd::run_freehand(action, cli.json, &style),
        Command::Mcp { action } => mcp_cmd::run_mcp(action),
        Command::Hook { action } => freehand_cmd::run_hook(action),
        Command::History {
            folder,
            harness,
            limit,
            action,
        } => history_cmd::run_history(
            folder.as_deref(),
            harness.as_deref(),
            limit,
            action,
            cli.json,
            &style,
        ),
        Command::Machines { action } => run_machines(action, cli.json, &style),
        Command::Endpoints { address, skip_port } => {
            run_endpoints(address.as_deref(), skip_port, cli.json, &style)
        }
        Command::Recommend {
            ram_gib,
            vram_gib,
            backend,
            free_vram_gib,
            working_set_gib,
            gpu_vendor,
            engines,
            catalog,
        } => run_recommend(
            RecommendArgs {
                ram_gib,
                vram_gib,
                backend: backend.map(Backend::from),
                free_vram_gib,
                working_set_gib,
                gpu_vendor,
                engines,
                catalog,
            },
            cli.json,
            &style,
        ),
        Command::Run { task, common } => harness_cmd::run_task(&task, &common, cli.json, &style),
        Command::Chat { common } => harness_cmd::run_chat(&common, cli.json, &style),
        Command::Today => today_cmd::run_today(cli.json, &style),
        Command::Routines { action } => routines_cmd::run_routines(action, cli.json, &style),
        Command::Work { action } => work_cmd::run_work(action, cli.json, &style),
        Command::Accounts { action } => work_cmd::profiles::run(action, cli.json, started_by_eva),
        Command::Session { action } => work_cmd::run_session(action, cli.json, &style),
        Command::Preset { action } => preset_cmd::run_preset(action, cli.json, &style),
        Command::Project { action } => project_cmd::run_project(action, cli.json, &style),
        Command::Sessions { action } => match action {
            None | Some(harness_cmd::SessionsAction::List) => {
                harness_cmd::run_sessions(cli.json, &style)
            }
        },
        Command::Settings { action } => settings_cmd::run_settings(action, cli.json, &style),
        Command::Lanes { action } => lanes_cmd::run_lanes(action, cli.json, &style),
        Command::Update(args) => update_cmd::run_update(&args, cli.json, &style),
        Command::Shortcut(args) => shortcut_cmd::run_shortcut(&args, cli.json, &style),
        Command::Version => run_version(cli.json),
    }
}

pub(crate) fn out_str(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

pub(crate) fn out_line(line: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(line.as_bytes())?;
    out.write_all(b"\n")?;
    out.flush()
}

pub(crate) fn print_json<T: Serialize>(value: &T) -> io::Result<ExitCode> {
    match serde_json::to_string_pretty(value) {
        Ok(text) => {
            out_line(&text)?;
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => {
            let _ = writeln!(io::stderr(), "Failed to format JSON output: {err}");
            Ok(ExitCode::from(1))
        }
    }
}

pub(crate) fn emit_error(message: &str, json: bool, code: u8) -> io::Result<ExitCode> {
    if json {
        let _ = print_json(&ErrorOutput { error: message })?;
    } else {
        let _ = writeln!(io::stderr(), "{message}");
    }
    Ok(ExitCode::from(code))
}

fn run_version(json: bool) -> io::Result<ExitCode> {
    let host = eva_setup::RealHost::new();
    let data_dir = setup_cmd::daemon_data_dir(&eva_setup::SetupHost::home_dir(&host));
    let runtime = service_cmd::RealServiceRuntime;
    run_version_with(&runtime, &data_dir, json)
}

fn run_version_with(
    runtime: &dyn service_cmd::ServiceRuntime,
    data_dir: &Path,
    json: bool,
) -> io::Result<ExitCode> {
    let version = env!("CARGO_PKG_VERSION");
    let daemon_info = service_cmd::probe_daemon_identity(runtime, data_dir)
        .ok()
        .and_then(|probe| match probe.identity {
            service_cmd::DaemonIdentity::ThisCopy(info) => Some(info),
            _ => None,
        });
    let daemon_running = daemon_info.is_some();
    let daemon_version = daemon_info.and_then(|info| info.version);

    if json {
        return print_json(&VersionOutput {
            name: "eva",
            version,
            home: data_dir.display().to_string(),
            daemon_running,
            daemon_version,
        });
    }

    out_line(&format!("eva {version}"))?;
    if daemon_running {
        if let Some(daemon_ver) = &daemon_version {
            out_line(&format!("eva-d {daemon_ver}"))?;
        }
        out_line(&format!("Home: {}", data_dir.display()))?;
    }
    Ok(ExitCode::SUCCESS)
}

const GOOGLE_SIGNIN_CHECK_ID: &str = "google-signin";
const PAGE_READING_CHECK_ID: &str = "page-reading";
const WORK_LEVEL_CHECK_ID: &str = "work-level";

/// The safety level row: ok at Safe and Balanced, a plain warning at Turbo or when the file is broken.
fn check_work_level(data_dir: &Path) -> DoctorRow {
    let title = "Safety level";
    match eva_worklevel::read(data_dir) {
        Err(msg) => DoctorRow::new(
            WORK_LEVEL_CHECK_ID,
            title,
            DoctorStatus::Warn,
            msg,
            "eva level safe",
        ),
        Ok(c) if c.level == eva_worklevel::WorkLevel::Turbo => DoctorRow::new(
            WORK_LEVEL_CHECK_ID,
            title,
            DoctorStatus::Warn,
            format!("Turbo: {}", c.level.tagline()),
            "Use Turbo only on a spare machine or a container. To lower it, run eva level balanced.",
        ),
        Ok(c) => DoctorRow::ok(
            WORK_LEVEL_CHECK_ID,
            title,
            format!("{}: {}", c.level.title(), c.level.tagline()),
        ),
    }
}
const CHAT_ENGINE_CHECK_ID: &str = "chat-engine";
const OTHER_EVA_COPY_CHECK_ID: &str = "other-eva-copy";

const LOCAL_PAGE_READER_URL: &str = "http://127.0.0.1:3002";

fn detected_local_page_reader(rows: &[DoctorRow]) -> Option<&'static str> {
    rows.iter().find_map(|row| {
        if row.id == "port-firecrawl"
            && row.status == DoctorStatus::Ok
            && row.detail.contains("running on port 3002")
        {
            Some(LOCAL_PAGE_READER_URL)
        } else {
            None
        }
    })
}

/// The page-reading service answering at [`LOCAL_PAGE_READER_URL`] on this computer, from the
/// doctor's port rows when they were checked, otherwise from a fresh port check.
fn local_page_reader_on_this_computer(rows: &[DoctorRow]) -> Option<&'static str> {
    detected_local_page_reader(rows).or_else(|| {
        if rows.iter().any(|r| r.id == "port-firecrawl") {
            None
        } else {
            eva_doctor::run_local(Some(&["ports"]), false)
                .ok()
                .and_then(|port_rows| detected_local_page_reader(&port_rows))
        }
    })
}

/// How a page-reading service answered the doctor's one request.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ReaderProbe {
    Answering,
    Rejected(u16),
    BadStatus(u16),
    NoAnswer(String),
}

impl ReaderProbe {
    fn is_answering(&self) -> bool {
        matches!(self, ReaderProbe::Answering)
    }

    /// The end of a sentence about the service, such as "is answering".
    fn says(&self) -> String {
        match self {
            ReaderProbe::Answering => "is answering".to_string(),
            ReaderProbe::Rejected(status) => format!("rejected the request (HTTP {status})"),
            ReaderProbe::BadStatus(status) => format!("returned HTTP {status}"),
            ReaderProbe::NoAnswer(err) => format!("did not answer ({err})"),
        }
    }
}

/// Send one GET to a page-reading service, with the key from `key_env` when that variable is set.
fn probe_page_reader(url: &str, key_env: Option<&str>) -> ReaderProbe {
    let mut headers = Vec::new();
    if let Some(env_name) = key_env {
        if let Ok(key) = env::var(env_name) {
            if !key.trim().is_empty() {
                headers.push(("Authorization".to_string(), format!("Bearer {}", key.trim())));
            }
        }
    }

    let transport = eva_webtools::UreqTransport;
    let req = eva_webtools::HttpRequest {
        method: eva_webtools::HttpMethod::Get,
        url: url.to_string(),
        headers,
        body: None,
        timeout: std::time::Duration::from_secs(3),
        max_response_bytes: 16 * 1024,
        resolved_addrs: None,
    };

    match eva_webtools::HttpTransport::send(&transport, req) {
        Ok(resp) if resp.status == 401 || resp.status == 403 => ReaderProbe::Rejected(resp.status),
        Ok(resp) if matches!(resp.status, 200..=405) => ReaderProbe::Answering,
        Ok(resp) => ReaderProbe::BadStatus(resp.status),
        Err(err) => ReaderProbe::NoAnswer(err.to_string()),
    }
}

/// Two reader addresses are the same service when they differ only by a closing slash.
fn same_reader_address(a: &str, b: &str) -> bool {
    a.trim().trim_end_matches('/') == b.trim().trim_end_matches('/')
}

/// What the doctor knows about the page reader of Eva's own chat (`eva-d`): the `eva.toml` it
/// was read from, and `[web]` in that file or the reason the file could not be read.
struct PageReadingDaemon<'a> {
    config_path: &'a Path,
    reader: Result<&'a settings_cmd::DaemonWebReader, &'a str>,
}

/// The "Page reading" row. Two programs read pages and each has its own setting:
/// `eva chat` and `eva run` read `web.reader_url` from `settings.toml` (`settings`), and Eva's
/// own chat (`eva-d`) reads `reader_url` under `[web]` in `eva.toml` (`daemon`). The row names
/// both, and asks each distinct address once whether it answers.
fn check_page_reading(
    settings: Option<&settings_cmd::EffectiveSettings>,
    local_reader_url: Option<&str>,
    daemon: &PageReadingDaemon<'_>,
) -> DoctorRow {
    let cli_url = settings.and_then(|s| s.web_reader_url.value.as_deref());
    let cli_key_env = settings.and_then(|s| s.web_reader_key_env.value.as_deref());
    let settings_file = settings
        .map(|s| s.settings_path.display().to_string())
        .unwrap_or_else(|| settings_cmd::SETTINGS_FILE_NAME.to_string());
    let config_file = daemon.config_path.display().to_string();

    let reader = match daemon.reader {
        Ok(reader) => reader,
        Err(err) => {
            return DoctorRow::new(
                PAGE_READING_CHECK_ID,
                "Page reading",
                DoctorStatus::Warn,
                format!(
                    "Could not tell which page reader Eva's own chat (eva-d) is set to use. {err}"
                ),
                format!("Correct {config_file}, then run: eva doctor page-reading"),
            );
        }
    };
    let daemon_url = reader.reader_url.as_deref();
    let daemon_key_env = reader.reader_key_env.as_deref();

    const CLI_START_FIX: &str = "Start the page-reading service or run `eva settings unset web.reader_url` to use the built-in reader.";
    const CLI_KEY_FIX: &str =
        "Check the API key environment variable configured in web.reader_key_env.";
    let cli_fix = |probe: &ReaderProbe| match probe {
        ReaderProbe::Rejected(_) => CLI_KEY_FIX.to_string(),
        _ => CLI_START_FIX.to_string(),
    };
    let daemon_fix = |probe: &ReaderProbe| {
        match probe {
            ReaderProbe::Rejected(_) => format!(
                "Check the API key in the environment variable named by `reader_key_env` under `[web]` in {config_file}."
            ),
            _ => format!(
                "Start the page-reading service, or remove `reader_url` under `[web]` in {config_file} and restart Eva (`eva service restart`) to use the built-in reader."
            ),
        }
    };
    let row = |all_answer: bool, detail: String, fix: String| {
        if all_answer {
            DoctorRow::ok(PAGE_READING_CHECK_ID, "Page reading", detail)
        } else {
            DoctorRow::new(
                PAGE_READING_CHECK_ID,
                "Page reading",
                DoctorStatus::Warn,
                detail,
                fix,
            )
        }
    };

    match (daemon_url, cli_url) {
        (None, None) => {
            if let Some(detected) = local_reader_url {
                return DoctorRow::ok(
                    PAGE_READING_CHECK_ID,
                    "Page reading",
                    format!(
                        "A page-reading service is answering on this computer at {detected}, but neither Eva's own chat (eva-d) nor `eva chat`/`eva run` is set to use it (pages are read with the built-in page reader). For Eva's own chat: add `reader_url = \"{detected}\"` under `[web]` in {config_file}, then restart Eva (`eva service restart`). For `eva chat` and `eva run`: eva settings set web.reader_url {detected}"
                    ),
                );
            }
            DoctorRow::ok(
                PAGE_READING_CHECK_ID,
                "Page reading",
                format!(
                    "Using the built-in page reader: no page-reading service is set. To set one for `eva chat` and `eva run`: eva settings set web.reader_url <url>. For Eva's own chat (eva-d): add `reader_url` under `[web]` in {config_file}, then restart Eva (`eva service restart`)."
                ),
            )
        }
        (Some(url), Some(other)) if same_reader_address(url, other) => {
            let probe = probe_page_reader(url, cli_key_env.or(daemon_key_env));
            let fix = match probe {
                ReaderProbe::Rejected(_) => format!(
                    "Check the API key environment variable configured in web.reader_key_env, and the one named by `reader_key_env` under `[web]` in {config_file}."
                ),
                _ => "Start the page-reading service.".to_string(),
            };
            row(
                probe.is_answering(),
                format!(
                    "The page-reading service at {url} {}. Eva's own chat (eva-d) and `eva chat`/`eva run` are both set to use it.",
                    probe.says()
                ),
                fix,
            )
        }
        (Some(url), None) => {
            let probe = probe_page_reader(url, daemon_key_env);
            let mut detail = format!(
                "Eva's own chat (eva-d) is set to use the page-reading service at {url} ({config_file}); it {}.",
                probe.says()
            );
            // With no settings loaded (settings.toml could not be read), nothing is known
            // about `eva chat` and `eva run`, so the row says nothing about them.
            if settings.is_some() {
                detail.push_str(" `eva chat` and `eva run` use the built-in page reader.");
                if probe.is_answering() {
                    detail.push_str(&format!(
                        " To use the service there too: eva settings set web.reader_url {url}"
                    ));
                }
            }
            row(probe.is_answering(), detail, daemon_fix(&probe))
        }
        (None, Some(url)) => {
            let probe = probe_page_reader(url, cli_key_env);
            let mut detail = format!(
                "`eva chat` and `eva run` use the page-reading service at {url} ({settings_file}); it {}. Eva's own chat (eva-d) has no page-reading service set.",
                probe.says()
            );
            if probe.is_answering() {
                detail.push_str(&format!(
                    " To use the service there too: add `reader_url = \"{url}\"` under `[web]` in {config_file}, then restart Eva (`eva service restart`)."
                ));
            }
            row(probe.is_answering(), detail, cli_fix(&probe))
        }
        (Some(daemon_url), Some(cli_url)) => {
            let daemon_probe = probe_page_reader(daemon_url, daemon_key_env);
            let cli_probe = probe_page_reader(cli_url, cli_key_env);
            let detail = format!(
                "Eva's own chat (eva-d) is set to use the page-reading service at {daemon_url} ({config_file}); it {}. `eva chat` and `eva run` use the one at {cli_url} ({settings_file}); it {}.",
                daemon_probe.says(),
                cli_probe.says()
            );
            let fix = match (daemon_probe.is_answering(), cli_probe.is_answering()) {
                (true, true) => String::new(),
                (false, true) => daemon_fix(&daemon_probe),
                (true, false) => cli_fix(&cli_probe),
                (false, false) => format!(
                    "For Eva's own chat: {} For `eva chat` and `eva run`: {}",
                    daemon_fix(&daemon_probe),
                    cli_fix(&cli_probe)
                ),
            };
            row(
                daemon_probe.is_answering() && cli_probe.is_answering(),
                detail,
                fix,
            )
        }
    }
}

pub(crate) struct CliDoctorEnv {
    inner: eva_doctor::RealEnv,
    data_dir: Option<PathBuf>,
}

impl CliDoctorEnv {
    pub(crate) fn with_data_dir(data_dir: PathBuf) -> Self {
        Self {
            inner: eva_doctor::RealEnv::new(),
            data_dir: Some(data_dir),
        }
    }
}

impl eva_doctor::HostEnv for CliDoctorEnv {
    fn os(&self) -> eva_doctor::Os {
        self.inner.os()
    }

    fn arch(&self) -> &str {
        self.inner.arch()
    }

    fn run(&self, argv: &[&str], timeout: std::time::Duration) -> (Option<i32>, String) {
        self.inner.run(argv, timeout)
    }

    fn run_discard_stdout(
        &self,
        argv: &[&str],
        timeout: std::time::Duration,
    ) -> eva_doctor::CommandOutcome {
        self.inner.run_discard_stdout(argv, timeout)
    }

    fn which(&self, name: &str) -> Option<String> {
        program_lookup::find_program(name).map(|p| p.to_string_lossy().into_owned())
    }

    fn read_file(&self, path: &Path) -> Option<String> {
        self.inner.read_file(path)
    }

    fn is_file(&self, path: &Path) -> bool {
        self.inner.is_file(path)
    }

    fn listening(&self, port: u16) -> bool {
        self.inner.listening(port)
    }

    fn local_text(&self, port: u16, path: &str) -> String {
        self.inner.local_text(port, path)
    }

    fn env_var(&self, name: &str) -> Option<String> {
        self.inner.env_var(name)
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.inner.home_dir()
    }

    fn data_dir(&self) -> PathBuf {
        self.data_dir
            .clone()
            .unwrap_or_else(|| self.inner.data_dir())
    }

    fn ensure_writable(&self, dir: &Path) -> bool {
        self.inner.ensure_writable(dir)
    }

    fn dir_mode(&self, dir: &Path) -> Option<u32> {
        self.inner.dir_mode(dir)
    }

    fn file_mode(&self, path: &Path) -> Option<u32> {
        self.inner.file_mode(path)
    }

    fn free_bytes(&self, dir: &Path) -> Option<u64> {
        self.inner.free_bytes(dir)
    }

    fn probe_vault(&self) -> eva_doctor::VaultInfo {
        self.inner.probe_vault()
    }

    fn vault_has_secret(&self, key: &str) -> Option<bool> {
        use eva_plugins::Vault;
        serve_cmd::CliVault::open(&self.data_dir())
            .has(eva_plugins::VAULT_SERVICE, key)
            .ok()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ConfiguredLane {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) kind: String,
    pub(crate) key_spec: Option<LaneKeySpec>,
}

fn default_true_bool() -> bool {
    true
}

#[derive(Debug, Default, Deserialize)]
struct DaemonLanesFile {
    #[serde(default)]
    lanes: Vec<DaemonLaneEntry>,
    #[serde(default)]
    models: Option<DaemonModelsSection>,
}

#[derive(Debug, Deserialize)]
struct DaemonLaneEntry {
    #[serde(default)]
    id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    kind: String,
    #[serde(default = "default_true_bool")]
    enabled: bool,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    api_key_env: String,
    #[serde(default)]
    vault_key: String,
    #[serde(default)]
    api_key_vault: String,
}

#[derive(Debug, Default, Deserialize)]
struct DaemonModelsSection {
    #[serde(default)]
    tier1_vertex_adc: Option<DaemonLegacyVertex>,
}

#[derive(Debug, Deserialize)]
struct DaemonLegacyVertex {
    #[serde(default = "default_true_bool")]
    enabled: bool,
    #[serde(default)]
    label: String,
    #[serde(default)]
    model: String,
}

#[derive(Debug, Default, Deserialize)]
struct MinimalSettingsFile {
    #[serde(default)]
    model: MinimalModelSection,
}

#[derive(Debug, Default, Deserialize)]
struct MinimalModelSection {
    #[serde(default)]
    provider: Option<String>,
}

fn is_loopback_url(url: &str) -> bool {
    let trimmed = url.trim().to_ascii_lowercase();
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(&trimmed);
    let host_port = rest.split('/').next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port
            .split(']')
            .next()
            .map(|h| h.trim_start_matches('['))
            .unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "0.0.0.0")
}

fn lane_key_spec_for(entry: &DaemonLaneEntry, id: &str, label: &str) -> Option<LaneKeySpec> {
    let env_name = entry.api_key_env.trim();
    if !env_name.is_empty() {
        return Some(LaneKeySpec {
            lane_id: id.to_string(),
            label: label.to_string(),
            source: LaneKeySource::EnvVar(env_name.to_string()),
        });
    }
    let vault_name = if !entry.vault_key.trim().is_empty() {
        entry.vault_key.trim()
    } else {
        entry.api_key_vault.trim()
    };
    if !vault_name.is_empty() {
        return Some(LaneKeySpec {
            lane_id: id.to_string(),
            label: label.to_string(),
            source: LaneKeySource::Vault(vault_name.to_string()),
        });
    }
    let raw_key = entry.api_key.trim();
    if let Some(var) = raw_key.strip_prefix("env:").map(str::trim) {
        if !var.is_empty() {
            return Some(LaneKeySpec {
                lane_id: id.to_string(),
                label: label.to_string(),
                source: LaneKeySource::EnvVar(var.to_string()),
            });
        }
    }
    if let Some(key) = raw_key.strip_prefix("vault:").map(str::trim) {
        if !key.is_empty() {
            return Some(LaneKeySpec {
                lane_id: id.to_string(),
                label: label.to_string(),
                source: LaneKeySource::Vault(key.to_string()),
            });
        }
    }
    if !raw_key.is_empty() && !is_loopback_url(&entry.base_url) {
        return Some(LaneKeySpec {
            lane_id: id.to_string(),
            label: label.to_string(),
            source: LaneKeySource::InlinePresent,
        });
    }
    None
}

pub(crate) fn try_load_configured_lanes(
    data_dir: &Path,
    settings_vertex: bool,
) -> Result<Vec<ConfiguredLane>, String> {
    let mut lanes = Vec::new();
    let config_path = data_dir.join(eva_setup::CONFIG_FILE_NAME);
    if config_path.is_file() {
        let raw = fs::read_to_string(&config_path)
            .map_err(|e| format!("Could not read config file '{}': {e}", config_path.display()))?;
        let parsed = toml::from_str::<DaemonLanesFile>(&raw)
            .map_err(|e| settings_cmd::format_toml_parse_error(&config_path, &raw, &e))?;
        if !parsed.lanes.is_empty() {
                for (idx, entry) in parsed.lanes.iter().enumerate() {
                    if !entry.enabled {
                        continue;
                    }
                    let kind = entry.kind.trim().to_ascii_lowercase();
                    if kind.is_empty() {
                        continue;
                    }
                    let id = if entry.id.trim().is_empty() {
                        format!("lane-{}", idx + 1)
                    } else {
                        entry.id.trim().to_string()
                    };
                    let label = if entry.label.trim().is_empty() {
                        id.clone()
                    } else {
                        entry.label.trim().to_string()
                    };
                    let key_spec = if kind == "vertex" {
                        None
                    } else {
                        lane_key_spec_for(entry, &id, &label)
                    };
                    lanes.push(ConfiguredLane {
                        id,
                        label,
                        kind,
                        key_spec,
                    });
                }
            } else if let Some(v) = parsed.models.and_then(|m| m.tier1_vertex_adc) {
                if v.enabled {
                    let label = if !v.label.trim().is_empty() {
                        v.label.trim().to_string()
                    } else if !v.model.trim().is_empty() {
                        format!("Google Vertex AI ({})", v.model.trim())
                    } else {
                        "Google Vertex AI".to_string()
                    };
                    lanes.push(ConfiguredLane {
                        id: "tier1_vertex_adc".to_string(),
                        label,
                        kind: "vertex".to_string(),
                        key_spec: None,
                    });
                }
            }
    }

    let settings_path = data_dir.join(settings_cmd::SETTINGS_FILE_NAME);
    let settings_has_vertex = if settings_vertex {
        true
    } else if settings_path.is_file() {
        let raw = fs::read_to_string(&settings_path).map_err(|e| {
            format!("Could not read settings file '{}': {e}", settings_path.display())
        })?;
        let parsed = toml::from_str::<MinimalSettingsFile>(&raw)
            .map_err(|e| settings_cmd::format_toml_parse_error(&settings_path, &raw, &e))?;
        parsed
            .model
            .provider
            .is_some_and(|p| p.trim().eq_ignore_ascii_case("vertex"))
    } else {
        false
    };
    if settings_has_vertex && !lanes.iter().any(|l| l.kind == "vertex") {
        lanes.push(ConfiguredLane {
            id: "vertex".to_string(),
            label: "Google Vertex AI".to_string(),
            kind: "vertex".to_string(),
            key_spec: None,
        });
    }

    Ok(lanes)
}

pub(crate) fn load_configured_lanes(
    data_dir: &Path,
    settings_vertex: bool,
) -> Vec<ConfiguredLane> {
    try_load_configured_lanes(data_dir, settings_vertex).unwrap_or_default()
}

fn check_chat_engine(config_path: &Path) -> DoctorRow {
    match settings_cmd::read_chat_engine_from_config(config_path) {
        Ok(sourced) => {
            let detail = match sourced.source {
                settings_cmd::ValueSource::Default => format!(
                    "Using \"{}\" (default; set with `eva settings set chat_engine harness`).",
                    sourced.value
                ),
                _ => format!(
                    "Using \"{}\" (from {}).",
                    sourced.value,
                    config_path.display()
                ),
            };
            DoctorRow::ok(CHAT_ENGINE_CHECK_ID, "Chat engine", detail)
        }
        Err(err) => DoctorRow::new(
            CHAT_ENGINE_CHECK_ID,
            "Chat engine",
            DoctorStatus::Warn,
            err,
            "Run: eva settings set chat_engine harness",
        ),
    }
}

fn check_other_eva_copy() -> Option<DoctorRow> {
    let other = service_cmd::detect_other_running_copy()?;
    let detail = match other.reported_dir {
        Some(dir) => format!(
            "Another copy of Eva is running at {} (data folder: {dir}).",
            other.url
        ),
        None => format!("Another copy of Eva is running at {}.", other.url),
    };
    Some(DoctorRow::ok(
        OTHER_EVA_COPY_CHECK_ID,
        "Other Eva copy",
        detail,
    ))
}

fn run_doctor(ids: &[String], active: bool, json: bool, style: &Style) -> io::Result<ExitCode> {
    let settings = settings_cmd::load_settings(&settings_cmd::SettingsOverrides::default()).ok();
    let settings_vertex = settings
        .as_ref()
        .is_some_and(|s| s.provider.value == settings_cmd::Provider::Vertex);
    let data_dir = settings_cmd::daemon_config_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(eva_data_dir);
    let configured_lanes = load_configured_lanes(&data_dir, settings_vertex);
    let has_vertex_lane = configured_lanes.iter().any(|l| l.kind == "vertex");
    let lane_key_specs: Vec<LaneKeySpec> = configured_lanes
        .iter()
        .filter_map(|l| l.key_spec.clone())
        .collect();
    let lane_key_ids: Vec<String> = lane_key_specs
        .iter()
        .map(|spec| {
            let mut sanitized = String::with_capacity(spec.lane_id.len());
            for ch in spec.lane_id.chars() {
                if ch.is_ascii_alphanumeric() {
                    sanitized.push(ch.to_ascii_lowercase());
                } else if !sanitized.ends_with('-') {
                    sanitized.push('-');
                }
            }
            let trimmed = sanitized.trim_matches('-');
            if trimmed.is_empty() {
                "lane-key-lane".to_string()
            } else {
                format!("lane-key-{trimmed}")
            }
        })
        .collect();

    let want_google_signin = has_vertex_lane
        && (ids.is_empty() || ids.iter().any(|id| id == GOOGLE_SIGNIN_CHECK_ID));
    let want_lane_keys = !lane_key_specs.is_empty()
        && (ids.is_empty()
            || ids
                .iter()
                .any(|id| id == "lane-keys" || lane_key_ids.iter().any(|k| k == id)));
    let want_page_reading =
        ids.is_empty() || ids.iter().any(|id| id == PAGE_READING_CHECK_ID);
    let want_chat_engine =
        ids.is_empty() || ids.iter().any(|id| id == CHAT_ENGINE_CHECK_ID);
    let want_other_copy =
        ids.is_empty() || ids.iter().any(|id| id == OTHER_EVA_COPY_CHECK_ID);
    let explicit_other_copy = ids.iter().any(|id| id == OTHER_EVA_COPY_CHECK_ID);
    let want_work_level = ids.is_empty() || ids.iter().any(|id| id == WORK_LEVEL_CHECK_ID);

    let other_ids: Vec<&str> = ids
        .iter()
        .map(String::as_str)
        .filter(|id| {
            *id != PAGE_READING_CHECK_ID
                && *id != CHAT_ENGINE_CHECK_ID
                && *id != OTHER_EVA_COPY_CHECK_ID
                && *id != WORK_LEVEL_CHECK_ID
                && !(has_vertex_lane && *id == GOOGLE_SIGNIN_CHECK_ID)
                && !(!lane_key_specs.is_empty()
                    && (*id == "lane-keys" || lane_key_ids.iter().any(|k| k == id)))
        })
        .collect();

    let mut rows = if ids.is_empty() {
        match eva_doctor::run_local(None, active) {
            Ok(rows) => rows,
            Err(err) => return emit_error(&err.to_string(), json, 2),
        }
    } else if other_ids.is_empty()
        && (want_google_signin
            || want_lane_keys
            || want_page_reading
            || want_chat_engine
            || want_other_copy
            || want_work_level)
    {
        Vec::new()
    } else {
        match eva_doctor::run_local(Some(other_ids.as_slice()), active) {
            Ok(rows) => rows,
            Err(err) => return emit_error(&err.to_string(), json, 2),
        }
    };

    refine_local_model_doctor_rows(&data_dir, &mut rows);

    let data_dir_for_level = data_dir.clone();
    let doctor_env = CliDoctorEnv::with_data_dir(data_dir);
    if want_google_signin {
        rows.push(check_google_signin(&doctor_env));
    }
    if want_lane_keys {
        for (spec, row_id) in lane_key_specs.iter().zip(lane_key_ids.iter()) {
            if ids.is_empty()
                || ids.iter().any(|id| id == "lane-keys" || id == row_id)
            {
                rows.push(check_lane_key(&doctor_env, spec));
            }
        }
    }
    if want_page_reading {
        // Tests set `EVA_NO_FIXED_PATHS=1`: a page reader that happens to run on the test computer
        // (at the fixed address `LOCAL_PAGE_READER_URL`) must not change what the row says.
        let local_reader = if program_lookup::fixed_paths_disabled() {
            None
        } else {
            local_page_reader_on_this_computer(&rows)
        };
        let daemon_config = settings_cmd::daemon_config_path();
        let daemon_reader = settings_cmd::read_web_reader_from_config(&daemon_config);
        rows.push(check_page_reading(
            settings.as_ref(),
            local_reader,
            &PageReadingDaemon {
                config_path: &daemon_config,
                reader: daemon_reader.as_ref().map_err(String::as_str),
            },
        ));
    }
    if want_chat_engine {
        rows.push(check_chat_engine(&settings_cmd::daemon_config_path()));
    }
    if want_other_copy {
        if let Some(row) = check_other_eva_copy() {
            rows.push(row);
        } else if explicit_other_copy {
            rows.push(DoctorRow::ok(
                OTHER_EVA_COPY_CHECK_ID,
                "Other Eva copy",
                "No other copy of Eva is answering on this computer.",
            ));
        }
    }

    if want_work_level {
        rows.push(check_work_level(&data_dir_for_level));
    }

    let counts = eva_doctor::counts(&rows);
    let ok = counts.fail == 0;

    if json {
        let out = DoctorOutput {
            checks: rows,
            counts,
            ok,
        };
        if print_json(&out)? != ExitCode::SUCCESS {
            return Ok(ExitCode::from(1));
        }
        return Ok(if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        });
    }

    for row in &rows {
        let raw_mark = match row.status {
            DoctorStatus::Ok => "[ok]  ",
            DoctorStatus::Warn => "[warn]",
            DoctorStatus::Fail => "[fail]",
            DoctorStatus::Skip => "[skip]",
        };
        let mark = match row.status {
            DoctorStatus::Ok => style.green(raw_mark),
            DoctorStatus::Warn => style.yellow(raw_mark),
            DoctorStatus::Fail => style.red(raw_mark),
            DoctorStatus::Skip => style.dim(raw_mark),
        };
        out_line(&format!("{mark} {:<20} {}", row.title, row.detail))?;
        if !row.fix.is_empty() {
            out_line(&format!("       fix: {}", row.fix))?;
        }
    }

    out_line("")?;
    let counts_line = format!(
        "{} ok, {}, {} failed, {} skipped",
        counts.ok,
        plural(counts.warn, "warning", "warnings"),
        counts.fail,
        counts.skip
    );
    let verdict = if counts.fail == 0 && counts.warn == 0 {
        style.green(&format!("Nothing is broken. All checks passed ({counts_line})."))
    } else if counts.fail == 0 {
        style.yellow(&format!(
            "Nothing is broken. {} ({counts_line}).",
            plural(counts.warn, "warning", "warnings")
        ))
    } else {
        style.red(&format!(
            "Found {} ({counts_line}).",
            plural(counts.fail, "broken check", "broken checks")
        ))
    };
    out_line(&verdict)?;
    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn refine_local_model_doctor_rows(data_dir: &Path, rows: &mut [DoctorRow]) {
    use eva_plugins::{Vault, VAULT_SERVICE};

    let config_path = data_dir.join(eva_setup::CONFIG_FILE_NAME);
    let Ok(raw) = fs::read_to_string(&config_path) else {
        return;
    };
    let Ok(parsed) = toml::from_str::<DaemonLanesFile>(&raw) else {
        return;
    };

    let mut targets: Vec<(String, String, Option<String>)> = Vec::new();
    let vault = serve_cmd::CliVault::open(data_dir);
    for lane in &parsed.lanes {
        if !lane.enabled {
            continue;
        }
        let kind = lane.kind.trim().to_ascii_lowercase();
        if kind != "local" && kind != "openai" {
            continue;
        }
        if !is_loopback_url(&lane.base_url) {
            continue;
        }
        let key = if !lane.api_key_vault.trim().is_empty() {
            vault
                .get(VAULT_SERVICE, lane.api_key_vault.trim())
                .ok()
                .flatten()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        } else if !lane.api_key_env.trim().is_empty() {
            env::var(lane.api_key_env.trim())
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        targets.push((lane.id.clone(), lane.base_url.clone(), key));
    }

    let single = targets.len() == 1;
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(2))
        .timeout_read(std::time::Duration::from_secs(2))
        .build();

    for (lane_id, base_url, api_key) in targets {
        let expected_row_id = if single {
            "local-model".to_string()
        } else {
            let mut sanitized = String::with_capacity(lane_id.len());
            for ch in lane_id.chars() {
                if ch.is_ascii_alphanumeric() {
                    sanitized.push(ch.to_ascii_lowercase());
                } else if !sanitized.ends_with('-') {
                    sanitized.push('-');
                }
            }
            let trimmed = sanitized.trim_matches('-');
            if trimmed.is_empty() {
                "local-model-lane".to_string()
            } else {
                format!("local-model-{trimmed}")
            }
        };

        let Some(row) = rows
            .iter_mut()
            .find(|r| r.id == expected_row_id && r.status == DoctorStatus::Warn)
        else {
            continue;
        };

        let trimmed = base_url.trim().trim_end_matches('/');
        let models_url = if trimmed.ends_with("/models") {
            trimmed.to_string()
        } else if trimmed.ends_with("/v1") {
            format!("{trimmed}/models")
        } else {
            format!("{trimmed}/v1/models")
        };
        let mut req = agent.get(&models_url);
        if let Some(key) = api_key.as_deref() {
            req = req.set("Authorization", &format!("Bearer {key}"));
        }
        match req.call() {
            Ok(resp) => {
                let mut names = Vec::new();
                if let Ok(doc) = resp.into_json::<serde_json::Value>() {
                    if let Some(arr) = doc.get("data").and_then(|d| d.as_array()) {
                        for item in arr {
                            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                                if !id.trim().is_empty() {
                                    names.push(id.trim().to_string());
                                }
                            }
                        }
                    }
                }
                let display_addr = trimmed.strip_suffix("/v1").unwrap_or(trimmed);
                let detail = if names.is_empty() {
                    format!("Answering at {display_addr} (no models reported).")
                } else {
                    format!("Serving {} at {display_addr}.", names.join(", "))
                };
                *row = DoctorRow::ok(row.id.clone(), row.title.clone(), detail);
            }
            Err(ureq::Error::Status(401 | 403, _)) => {
                *row = DoctorRow::new(
                    row.id.clone(),
                    row.title.clone(),
                    DoctorStatus::Warn,
                    serve_cmd::SERVER_KEY_REQUIRED_MSG,
                    "Run `eva serve key` to see the key, or configure the lane with `eva lanes add`.",
                );
            }
            Err(_) => {}
        }
    }
}

fn run_endpoints(
    address: Option<&str>,
    skip_port: Option<u16>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let api_key = env::var(ENDPOINT_KEY_ENV).unwrap_or_default();
    let data_dir = eva_data_dir();
    if let Some(addr) = address {
        let effective_key = if api_key.trim().is_empty() {
            serve_cmd::managed_server_key_for_url(&data_dir, addr).unwrap_or_default()
        } else {
            api_key
        };
        match eva_endpoints::probe(addr, &effective_key) {
            Ok(endpoint) => {
                if json {
                    return print_json(&endpoint);
                }
                print_endpoint_line(&endpoint, style)?;
                Ok(ExitCode::SUCCESS)
            }
            Err(err) => emit_error(&err.to_string(), json, 1),
        }
    } else {
        let mut result = eva_endpoints::scan(skip_port);
        serve_cmd::enrich_scan_with_managed_server(&data_dir, &mut result);
        if json {
            return print_json(&result);
        }

        if result.endpoints.is_empty() {
            out_line("No running model servers found on this machine.")?;
        } else {
            for endpoint in &result.endpoints {
                print_endpoint_line(endpoint, style)?;
            }
        }
        for hint in &result.hints {
            out_line(&format!("Note: {}", hint.text))?;
        }
        Ok(ExitCode::SUCCESS)
    }
}

fn print_endpoint_line(endpoint: &DescribedEndpoint, style: &Style) -> io::Result<()> {
    let kind = if endpoint.label.is_empty() {
        endpoint.kind.as_str()
    } else {
        endpoint.label.as_str()
    };
    let models = format_models(&endpoint.models, endpoint.auth);
    let context = format_context_window(&endpoint.models);
    out_line(&format!(
        "{}  {}  models: {}  context: {}",
        endpoint.base, kind, models, context
    ))?;
    for warning in &endpoint.warnings {
        out_line(&format!("  {}", style.yellow(&format!("warning: {warning}"))))?;
    }
    Ok(())
}

pub(crate) fn format_models(models: &[ModelInfo], auth: AuthState) -> String {
    if models.is_empty() {
        return match auth {
            AuthState::Required => serve_cmd::SERVER_KEY_REQUIRED_MSG.to_string(),
            AuthState::Rejected => "none (API key rejected)".to_string(),
            AuthState::None | AuthState::Accepted => "none".to_string(),
        };
    }
    const MAX_SHOWN: usize = 3;
    let shown: Vec<&str> = models
        .iter()
        .take(MAX_SHOWN)
        .map(|m| m.id.as_str())
        .collect();
    if models.len() > MAX_SHOWN {
        format!("{} (+{} more)", shown.join(", "), models.len() - MAX_SHOWN)
    } else {
        shown.join(", ")
    }
}

fn format_context_window(models: &[ModelInfo]) -> String {
    let mut min_ctx: Option<u64> = None;
    let mut max_ctx: Option<u64> = None;
    for m in models {
        if let Some(ctx) = m.context {
            min_ctx = Some(min_ctx.map_or(ctx, |v| v.min(ctx)));
            max_ctx = Some(max_ctx.map_or(ctx, |v| v.max(ctx)));
        }
    }
    match (min_ctx, max_ctx) {
        (Some(lo), Some(hi)) if lo == hi => format!("{} tokens", format_commas(lo)),
        (Some(lo), Some(hi)) => format!("{}-{} tokens", format_commas(lo), format_commas(hi)),
        _ => "unknown".to_string(),
    }
}

fn format_commas(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

struct RecommendArgs {
    ram_gib: Option<f64>,
    vram_gib: Option<f64>,
    backend: Option<Backend>,
    free_vram_gib: Option<f64>,
    working_set_gib: Option<f64>,
    gpu_vendor: Option<String>,
    engines: Vec<String>,
    catalog: Option<PathBuf>,
}

fn validate_non_negative(name: &str, value: Option<f64>) -> Result<(), String> {
    if let Some(v) = value {
        if !v.is_finite() || v < 0.0 {
            return Err(format!("{name} must be a non-negative number."));
        }
    }
    Ok(())
}

fn load_catalog_override(path: &Path) -> Result<Vec<CatalogEntry>, String> {
    if let Ok(catalog) =
        eva_catalog::load_catalog_from_path(path, None, EngineArgsPolicy::AcceptAll)
    {
        return Ok(catalog
            .entries
            .iter()
            .map(eva_catalog::CatalogEntry::to_recommend_entry)
            .collect());
    }
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("Could not read catalog {}: {err}", path.display()))?;
    let parsed: CatalogFile = serde_json::from_str(&raw)
        .map_err(|err| format!("Could not parse catalog {}: {err}", path.display()))?;
    Ok(match parsed {
        CatalogFile::List(entries) => entries,
        CatalogFile::Wrapped { allowed } => allowed,
    })
}

fn map_backend(backend: HardwareBackend) -> Backend {
    match backend {
        HardwareBackend::Cuda => Backend::Cuda,
        HardwareBackend::Vulkan => Backend::Vulkan,
        HardwareBackend::Metal => Backend::Metal,
        HardwareBackend::Cpu => Backend::Cpu,
    }
}

fn run_hardware(json: bool, style: &Style) -> io::Result<ExitCode> {
    let info = eva_hardware::hardware_info(true);
    if json {
        return print_json(&info);
    }

    let cpu_name = if info.cpu.is_empty() {
        "unknown"
    } else {
        info.cpu.as_str()
    };
    if info.cpu_cores > 0 {
        out_line(&format!(
            "Processor: {cpu_name} ({})",
            plural(info.cpu_cores, "core", "cores")
        ))?;
    } else {
        out_line(&format!("Processor: {cpu_name}"))?;
    }

    let mem_extra = if info.unified {
        match (info.working_set_gib, info.working_set_source) {
            (Some(ws), Some(WorkingSetSource::Metal)) => format!(
                " (unified; Metal working set {} GiB)",
                format_gib(ws)
            ),
            (Some(ws), Some(WorkingSetSource::Estimate)) => format!(
                " (unified; estimated working set {} GiB)",
                format_gib(ws)
            ),
            _ => " (unified)".to_string(),
        }
    } else {
        String::new()
    };
    out_line(&format!(
        "Memory:    {} GiB total, {} GiB free{mem_extra}",
        format_gib(info.ram_gib),
        format_gib(info.ram_free_gib)
    ))?;

    if info.gpus.is_empty() {
        out_line("GPU:       none detected")?;
    } else {
        for (idx, gpu) in info.gpus.iter().enumerate() {
            let label = if info.gpus.len() == 1 {
                "GPU:      ".to_string()
            } else {
                format!("GPU {}:    ", idx + 1)
            };
            let name = if gpu.name.is_empty() {
                gpu.vendor.label()
            } else {
                gpu.name.as_str()
            };
            let mem = match (gpu.memory_gib, gpu.free_gib) {
                (Some(total), Some(free)) => {
                    format!("{} GiB ({} GiB free)", format_gib(total), format_gib(free))
                }
                (Some(total), None) => format!("{} GiB", format_gib(total)),
                (None, _) => "memory unknown".to_string(),
            };
            let source = match gpu.source {
                GpuSource::Unknown => "source unknown",
                other => other.as_str(),
            };
            let shared = if gpu.shared_memory { ", shared" } else { "" };
            out_line(&format!("{label} {name} — {mem}{shared} (from {source})"))?;
        }
    }

    out_line(&format!("Backend:   {}", info.backend.as_str()))?;

    for item in &info.unknown {
        out_line(&style.yellow(&format!("Unknown:   {item}")))?;
    }
    for note in &info.notes {
        out_line(&format!("Note:      {note}"))?;
    }

    Ok(ExitCode::SUCCESS)
}

pub(crate) fn run_models(
    library_override: Option<&Path>,
    catalog_override: Option<&Path>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let catalog = match catalog_override {
        Some(path) => eva_catalog::load_catalog_from_path(path, None, EngineArgsPolicy::AcceptAll),
        None => eva_catalog::load_catalog(None, EngineArgsPolicy::AcceptAll),
    };
    let catalog = match catalog {
        Ok(cat) => cat,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    let library = library_override
        .map(PathBuf::from)
        .unwrap_or_else(default_models_dir);

    let mut items = Vec::with_capacity(catalog.entries.len());
    for entry in &catalog.entries {
        let disk = match eva_catalog::installed(entry, &library) {
            Ok(st) => st,
            Err(err) => return emit_error(&err.to_string(), json, 1),
        };
        items.push(ModelListItem {
            id: entry.id.clone(),
            label: entry.label.clone(),
            engine: entry.engine.clone(),
            download_bytes: entry.download_bytes,
            min_memory_gib: resolve_model_memory_gib(entry),
            backends: entry.backends.clone(),
            status: entry.status,
            installed: disk.installed,
            have_bytes: disk.have_bytes,
            total_bytes: disk.total_bytes,
            model_path: disk.model,
        });
    }

    if json {
        return print_json(&ModelsOutput {
            library: library.to_string_lossy().into_owned(),
            meta: catalog.meta,
            models: items,
        });
    }

    if items.is_empty() {
        out_line("No models in the catalog.")?;
        return Ok(ExitCode::SUCCESS);
    }

    let id_width = items.iter().map(|m| m.id.len()).max().unwrap_or(0);
    for item in &items {
        let size = format_bytes(item.download_bytes);
        let backends: Vec<&str> = item.backends.iter().map(|b| backend_label(*b)).collect();
        let memory_text = format_model_memory(item.min_memory_gib, &backends);
        let disk_text = if item.installed {
            style.green("on disk")
        } else if item.have_bytes > 0 {
            style.yellow(&format!(
                "partial ({}/{})",
                format_bytes(item.have_bytes),
                format_bytes(item.total_bytes)
            ))
        } else {
            style.dim("not on disk")
        };
        out_line(&format!(
            "{:<id_width$}  {:>8}  {:<40}  {}  ({})",
            item.id, size, memory_text, disk_text, item.label
        ))?;
    }

    Ok(ExitCode::SUCCESS)
}

fn resolve_model_memory_gib(entry: &eva_catalog::CatalogEntry) -> Option<f64> {
    if entry.min_memory_gib > 0.0 {
        return Some(entry.min_memory_gib);
    }
    let rec_entry = entry.to_recommend_entry();
    let backend = entry.backends.first().copied().unwrap_or(Backend::Cpu);
    eva_recommend::need(&rec_entry, backend)
        .need_gib
        .filter(|&v| v > 0.0)
}

fn format_model_memory(min_memory_gib: Option<f64>, backends: &[&str]) -> String {
    let backend_text = backends.join("/");
    match min_memory_gib {
        Some(v) if v < 10.0 => format!("needs {v:.1} GiB ({backend_text})"),
        Some(v) => {
            let num = if (v - v.round()).abs() < 1e-6 {
                format!("{v:.0}")
            } else {
                format!("{v:.1}")
            };
            format!("needs {num} GiB ({backend_text})")
        }
        None => format!("size not known ({backend_text})"),
    }
}

pub(crate) enum ConfirmError {
    NoTerminal(String),
    Io(String),
}

impl ConfirmError {
    pub(crate) fn message(&self) -> &str {
        match self {
            ConfirmError::NoTerminal(msg) | ConfirmError::Io(msg) => msg,
        }
    }

    pub(crate) fn exit_code(&self) -> u8 {
        match self {
            ConfirmError::NoTerminal(_) => 2,
            ConfirmError::Io(_) => 1,
        }
    }
}

pub(crate) fn confirm_yes_no<R: BufRead>(
    prompt: &str,
    action: &str,
    is_tty: bool,
    json: bool,
    reader: &mut R,
) -> Result<bool, ConfirmError> {
    let no_terminal_msg = || {
        ConfirmError::NoTerminal(format!(
            "This command needs an answer and there is no terminal; pass --yes to {action} without asking."
        ))
    };
    if json && !is_tty {
        return Err(no_terminal_msg());
    }
    let mut err = io::stderr();
    err.write_all(prompt.as_bytes())
        .and_then(|_| err.flush())
        .map_err(|e| ConfirmError::Io(format!("Could not write prompt: {e}")))?;
    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .map_err(|e| ConfirmError::Io(format!("Could not read confirmation: {e}")))?;
    if n == 0 {
        if !is_tty {
            return Err(no_terminal_msg());
        }
        return Ok(false);
    }
    let trimmed = line.trim().to_ascii_lowercase();
    Ok(matches!(trimmed.as_str(), "y" | "yes"))
}

fn default_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let raw = env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .or_else(|| env::var_os("HOME").filter(|v| !v.is_empty()));
    #[cfg(not(windows))]
    let raw = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| env::var_os("USERPROFILE").filter(|v| !v.is_empty()));
    raw.map(PathBuf::from)
}

/// Resolve the default Eva data directory matching `eva_local::default_data_dir()` and `eva-daemon`.
///
/// Order:
/// 1. `EVA_HOME` when present and non-empty.
/// 2. `<home>/.eva-runtime` (unified with `eva-daemon` and `eva-control`).
/// 3. Backward-compatible fallback to `<home>/.eva` when `<home>/.eva-runtime` has neither
///    `integrations.json` nor `machines.json` while `<home>/.eva` does.
pub(crate) fn resolve_eva_data_dir(
    eva_home: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
) -> PathBuf {
    if let Some(dir) = eva_home.filter(|v| !v.to_string_lossy().trim().is_empty()) {
        return PathBuf::from(dir);
    }
    let Some(home) = home.filter(|p| !p.as_os_str().is_empty()) else {
        return PathBuf::from(".eva-runtime");
    };
    let runtime_dir = home.join(".eva-runtime");
    let legacy_dir = home.join(".eva");
    let runtime_has_store = runtime_dir.join(eva_plugins::STORE_FILE).is_file()
        || runtime_dir.join("machines.json").is_file();
    let legacy_has_store = legacy_dir.join(eva_plugins::STORE_FILE).is_file()
        || legacy_dir.join("machines.json").is_file();
    if !runtime_has_store && legacy_has_store {
        return legacy_dir;
    }
    runtime_dir
}

pub(crate) fn eva_data_dir() -> PathBuf {
    let eva_home = env::var_os("EVA_HOME");
    let home = default_home_dir();
    resolve_eva_data_dir(eva_home.as_deref(), home.as_deref())
}

pub(crate) fn default_models_dir() -> PathBuf {
    eva_data_dir().join("models")
}

pub(crate) fn resolve_saved_machine<H: eva_machines::MachineHost>(
    machines: &Machines<H>,
    name_or_target: &str,
) -> Result<(String, String), String> {
    let needle = name_or_target.trim();
    let labels = machines.labels();
    let by_label: Vec<(&String, &String)> = labels
        .iter()
        .filter(|(_, label)| label.as_str() == needle)
        .collect();
    if by_label.len() == 1 {
        let (host, label) = by_label[0];
        return Ok((label.clone(), host.clone()));
    }
    if by_label.len() > 1 {
        return Err(format!(
            "More than one saved machine is named '{needle}'. Use the target address instead."
        ));
    }
    if let Some(label) = labels.get(needle) {
        return Ok((label.clone(), needle.to_string()));
    }
    Err(format!(
        "No saved machine named '{needle}'. Run `eva machines` to see saved machines."
    ))
}

fn describe_remote_machine(info: &Value) -> String {
    let Some(obj) = info.as_object() else {
        return "remote machine".to_string();
    };
    let mut parts = Vec::new();
    for key in ["hostname", "host", "name"] {
        if let Some(s) = obj.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            parts.push(s.to_string());
            break;
        }
    }
    let os = obj.get("os").and_then(Value::as_str).filter(|s| !s.is_empty());
    let arch = obj
        .get("arch")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    match (os, arch) {
        (Some(o), Some(a)) => parts.push(format!("{o}/{a}")),
        (Some(o), None) => parts.push(o.to_string()),
        (None, Some(a)) => parts.push(a.to_string()),
        (None, None) => {}
    }
    if let Some(label) = obj
        .get("label")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        parts.push(label.to_string());
    } else if let Some(cpu) = obj
        .get("cpu")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        parts.push(cpu.to_string());
    }
    if let Some(ram) = obj.get("ram_gib").and_then(Value::as_f64) {
        if ram > 0.0 {
            parts.push(format!("{} GiB RAM", format_gib(ram)));
        }
    }
    if let Some(gpu) = obj
        .get("gpu")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        parts.push(gpu.to_string());
    } else if let Some(gpus) = obj.get("gpus").and_then(Value::as_array) {
        let names: Vec<&str> = gpus
            .iter()
            .filter_map(|g| g.get("name").and_then(Value::as_str))
            .filter(|s| !s.is_empty())
            .collect();
        if !names.is_empty() {
            parts.push(names.join(", "));
        }
    }
    if parts.is_empty() {
        "remote machine".to_string()
    } else {
        parts.join(", ")
    }
}

pub(crate) fn cli_machine_error(message: &str, name: &str) -> String {
    message
        .replace(
            "use Pair through SSH once, then retry.",
            &format!("run `eva machines pair {name}` once, then retry."),
        )
        .replace(
            "use Check connection, then retry.",
            &format!("run `eva machines check {name}`, then retry."),
        )
}

fn build_local_pair_command(
    machines: &Machines<SystemHost>,
    target: &str,
    remote_line: &str,
) -> String {
    let quoted = eva_machines::shlex_quote(remote_line);
    let mut parts = vec!["ssh".to_string()];
    if machines.require_pq_kex(target) {
        parts.push("-o".to_string());
        parts.push(eva_machines::PQ_KEX_OPTION.to_string());
    }
    if let Some(port) = machines.port(target) {
        parts.push("-p".to_string());
        parts.push(port.to_string());
    }
    parts.push(target.to_string());
    parts.push(quoted);
    parts.join(" ")
}

pub(crate) fn format_unix_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02} {hour:02}:{minute:02} UTC")
}

fn plain_kex_description(kex_algorithm: Option<&str>, pq_kex: bool) -> String {
    match (kex_algorithm, pq_kex) {
        (Some(alg), true) => format!("post-quantum ({alg})"),
        (Some(alg), false) => format!("classical ({alg})"),
        (None, true) => "post-quantum".to_string(),
        (None, false) => "unknown".to_string(),
    }
}

fn to_last_check_output(lc: LastCheck) -> LastCheckOutput {
    let kex_plain = plain_kex_description(lc.kex_algorithm.as_deref(), lc.pq_kex);
    let checked_when = format_unix_utc(lc.checked);
    LastCheckOutput {
        reachable: lc.reachable,
        kex_algorithm: lc.kex_algorithm,
        pq_kex: lc.pq_kex,
        kex_plain,
        error: lc.error,
        checked: lc.checked,
        checked_when,
    }
}

fn format_last_check_plain(lc: Option<&LastCheckOutput>, style: &Style) -> String {
    let Some(lc) = lc else {
        return style.dim("never checked");
    };
    let reach = if lc.reachable {
        style.green("reachable")
    } else {
        style.red("unreachable")
    };
    let kex = if lc.reachable {
        format!(", key exchange: {}", lc.kex_plain)
    } else if let Some(err) = &lc.error {
        format!(" ({err})")
    } else {
        String::new()
    };
    format!(
        "{reach}{kex}, checked {}",
        machines_cmd::format_unix_local_and_utc(lc.checked)
    )
}

fn run_machines(action: Option<MachinesAction>, json: bool, style: &Style) -> io::Result<ExitCode> {
    let machines = Machines::new(eva_data_dir(), SystemHost::new());
    match action {
        None | Some(MachinesAction::List) => {
            let items: Vec<MachineListItem> = machines
                .list()
                .into_iter()
                .map(|m| {
                    let open_forwards = machines.open_forward_count(&m.target);
                    MachineListItem {
                        name: m.label,
                        target: m.target,
                        port: m.port,
                        os: m.os,
                        require_pq_kex: m.require_pq_kex,
                        open_forwards,
                        checked: m.checked,
                        last_check: m.last_check.map(to_last_check_output),
                    }
                })
                .collect();

            if json {
                return print_json(&MachinesListOutput { machines: items });
            }

            if items.is_empty() {
                out_line("No saved machines. Add one with: eva machines add <name> <user@host>")?;
                return Ok(ExitCode::SUCCESS);
            }

            let name_w = items.iter().map(|m| m.name.len()).max().unwrap_or(0);
            let target_w = items.iter().map(|m| m.target.len()).max().unwrap_or(0);
            for item in &items {
                let port_label = item
                    .port
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| "default".to_string());
                let os_label = match item.os {
                    Some(RemoteOs::Posix) => "posix",
                    Some(RemoteOs::Windows) => "windows",
                    None => "unchecked",
                };
                let pq_label = if item.require_pq_kex { "on" } else { "off" };
                let last_check_label = format_last_check_plain(item.last_check.as_ref(), style);
                out_line(&format!(
                    "{:<name_w$}  {:<target_w$}  port: {:<7}  os: {:<9}  require-pq: {:<3}  forwards: {:<2}  last check: {}",
                    item.name, item.target, port_label, os_label, pq_label, item.open_forwards, last_check_label
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Some(MachinesAction::Add { name, target, port }) => {
            match machines.save_with_port(&name, &target, port) {
                Ok(clean_target) => {
                    let saved_name = machines
                        .labels()
                        .remove(&clean_target)
                        .unwrap_or_else(|| clean_target.clone());
                    let saved_port = machines.port(&clean_target);
                    if json {
                        return print_json(&MachineAddOutput {
                            name: saved_name,
                            target: clean_target,
                            port: saved_port,
                        });
                    }
                    if let Some(p) = saved_port {
                        out_line(&format!(
                            "Saved machine {saved_name} ({clean_target}, port {p})."
                        ))?;
                    } else {
                        out_line(&format!("Saved machine {saved_name} ({clean_target})."))?;
                    }
                    Ok(ExitCode::SUCCESS)
                }
                Err(err) => emit_error(&err.to_string(), json, 1),
            }
        }
        Some(MachinesAction::Check { name }) => {
            let (label, target) = match resolve_saved_machine(&machines, &name) {
                Ok(pair) => pair,
                Err(msg) => return emit_error(&msg, json, 1),
            };
            let saved_port = machines.port(&target);
            match machines.check(&target) {
                Ok(result) => {
                    let stored_last = machines.last_check(&target).map(to_last_check_output);
                    let quantum_summary = if result.pq_kex {
                        "This connection uses post-quantum key exchange and resists a future quantum computer."
                    } else if result.kex_algorithm.is_some() {
                        "This connection does not use post-quantum key exchange and does not resist a future quantum computer."
                    } else {
                        "Could not read the negotiated key exchange algorithm, so resistance to a future quantum computer is unknown."
                    };

                    if json {
                        return print_json(&MachineCheckOutput {
                            name: label,
                            target,
                            port: saved_port,
                            info: result.info,
                            kex_algorithm: result.kex_algorithm,
                            pq_kex: result.pq_kex,
                            quantum_resistant: result.pq_kex,
                            quantum_summary,
                            last_check: stored_last,
                        });
                    }

                    let summary = describe_remote_machine(&result.info);
                    out_line(&format!("Machine:      {label} ({target}) — {summary}"))?;
                    if let Some(p) = saved_port {
                        out_line(&format!("Port:         {p}"))?;
                    }
                    let kex_display =
                        plain_kex_description(result.kex_algorithm.as_deref(), result.pq_kex);
                    out_line(&format!("Key exchange: {kex_display}"))?;
                    if let Some(lc) = stored_last.as_ref() {
                        out_line(&format!(
                            "Last check:   {}",
                            format_last_check_plain(Some(lc), style)
                        ))?;
                    }
                    let sentence = if result.pq_kex {
                        style.green(quantum_summary)
                    } else {
                        style.yellow(quantum_summary)
                    };
                    out_line(&sentence)?;
                    Ok(ExitCode::SUCCESS)
                }
                Err(err) => emit_error(&cli_machine_error(&err.to_string(), &label), json, 1),
            }
        }
        Some(MachinesAction::Pair { name }) => {
            let (label, target) = match resolve_saved_machine(&machines, &name) {
                Ok(pair) => pair,
                Err(msg) => return emit_error(&msg, json, 1),
            };
            match machines.pairing_line(&target) {
                Ok(remote_line) => {
                    let command = build_local_pair_command(&machines, &target, &remote_line);
                    if json {
                        return print_json(&MachinePairOutput {
                            name: label,
                            target,
                            command,
                        });
                    }
                    out_line(&format!(
                        "Run this command on this computer to accept the host key and pair {label} ({target}):"
                    ))?;
                    out_line(&command)?;
                    Ok(ExitCode::SUCCESS)
                }
                Err(err) => emit_error(&cli_machine_error(&err.to_string(), &label), json, 1),
            }
        }
        Some(MachinesAction::RequirePq { name, state }) => {
            let (label, target) = match resolve_saved_machine(&machines, &name) {
                Ok(pair) => pair,
                Err(msg) => return emit_error(&msg, json, 1),
            };
            let enabled = matches!(state, ToggleArg::On);
            match machines.set_require_pq_kex(&target, enabled) {
                Ok(()) => {
                    if json {
                        return print_json(&MachineRequirePqOutput {
                            name: label,
                            target,
                            require_pq_kex: enabled,
                        });
                    }
                    let word = if enabled { "on" } else { "off" };
                    out_line(&format!(
                        "Post-quantum key exchange for {label} ({target}): {word}."
                    ))?;
                    Ok(ExitCode::SUCCESS)
                }
                Err(err) => emit_error(&cli_machine_error(&err.to_string(), &label), json, 1),
            }
        }
        Some(MachinesAction::Remove { name, yes }) => machines_cmd::run_remove(name, yes, json),
        Some(MachinesAction::Forward {
            name,
            remote_port,
            local_port,
            dry_run,
        }) => machines_cmd::run_forward(name, remote_port, local_port, dry_run, json),
        Some(MachinesAction::Forwards) => machines_cmd::run_forwards(json, style),
        Some(MachinesAction::Unforward { name, remote_port }) => {
            machines_cmd::run_unforward(name, remote_port, json)
        }
    }
}

fn run_recommend(args: RecommendArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    for (flag, val) in [
        ("--ram-gib", args.ram_gib),
        ("--vram-gib", args.vram_gib),
        ("--free-vram-gib", args.free_vram_gib),
        ("--working-set-gib", args.working_set_gib),
    ] {
        if let Err(msg) = validate_non_negative(flag, val) {
            return emit_error(&msg, json, 2);
        }
    }

    let detected_hw = eva_hardware::hardware_info(true);
    let detected_backend = map_backend(detected_hw.backend);

    let mut detected = Vec::new();
    let mut given = Vec::new();
    let mut assumed = Vec::new();

    let ram_gib = match args.ram_gib {
        Some(v) => {
            given.push(format!("ram_gib = {} GiB", format_gib(v)));
            v
        }
        None if detected_hw.ram_gib > 0.0 => {
            detected.push(format!("ram_gib = {} GiB", format_gib(detected_hw.ram_gib)));
            detected_hw.ram_gib
        }
        None => {
            assumed.push(format!(
                "ram_gib = {} GiB (could not detect system memory)",
                format_gib(DEFAULT_RAM_GIB)
            ));
            DEFAULT_RAM_GIB
        }
    };

    let backend = match args.backend {
        Some(b) => {
            given.push(format!("backend = {}", backend_label(b)));
            b
        }
        None if args.vram_gib.is_some() && detected_backend == Backend::Cpu => {
            assumed.push("backend = cuda (inferred from --vram-gib)".to_string());
            Backend::Cuda
        }
        None => {
            detected.push(format!("backend = {}", backend_label(detected_backend)));
            detected_backend
        }
    };

    let memory_gib = match args.vram_gib {
        Some(v) => {
            given.push(format!("vram_gib = {} GiB", format_gib(v)));
            Some(v)
        }
        None if backend == Backend::Cpu => None,
        None => match detected_hw.memory_gib {
            Some(v) => {
                detected.push(format!("vram_gib = {} GiB", format_gib(v)));
                Some(v)
            }
            None => {
                if matches!(backend, Backend::Cuda | Backend::Vulkan) {
                    assumed.push(
                        "vram_gib = unknown (memory sizing will fall back to system RAM)"
                            .to_string(),
                    );
                }
                None
            }
        },
    };

    let free_gib = match args.free_vram_gib {
        Some(v) => {
            given.push(format!("free_vram_gib = {} GiB", format_gib(v)));
            Some(v)
        }
        None if args.vram_gib.is_some() || backend == Backend::Cpu => None,
        None => detected_hw.free_gib.inspect(|&v| {
            detected.push(format!("free_vram_gib = {} GiB", format_gib(v)));
        }),
    };

    let working_set_gib = match args.working_set_gib {
        Some(v) => {
            given.push(format!("working_set_gib = {} GiB", format_gib(v)));
            Some(v)
        }
        None if backend == Backend::Metal => {
            if args.ram_gib.is_none() {
                match (detected_hw.working_set_gib, detected_hw.working_set_source) {
                    (Some(v), Some(WorkingSetSource::Metal)) => {
                        detected.push(format!("working_set_gib = {} GiB", format_gib(v)));
                        Some(v)
                    }
                    (Some(v), _) => {
                        assumed.push(format!(
                            "working_set_gib = {} GiB (estimated from system RAM)",
                            format_gib(v)
                        ));
                        Some(v)
                    }
                    (None, _) => {
                        assumed.push("working_set_gib = estimated from system RAM".to_string());
                        None
                    }
                }
            } else {
                assumed.push("working_set_gib = estimated from system RAM".to_string());
                None
            }
        }
        None => None,
    };

    let gpu_vendor = match args.gpu_vendor {
        Some(vendor) => {
            given.push(format!("gpu_vendor = {vendor}"));
            Some(vendor)
        }
        None if detected_hw.gpu_vendor != HardwareGpuVendor::None => {
            let vendor = detected_hw.gpu_vendor.as_str().to_string();
            detected.push(format!("gpu_vendor = {vendor}"));
            Some(vendor)
        }
        None => None,
    };

    if !args.engines.is_empty() {
        given.push(format!("engines = {}", args.engines.join(", ")));
    }

    let (entries, catalog_loaded) = match &args.catalog {
        Some(path) => match load_catalog_override(path) {
            Ok(entries) => {
                given.push(format!(
                    "catalog = {} ({} entries)",
                    path.display(),
                    entries.len()
                ));
                (entries, true)
            }
            Err(msg) => return emit_error(&msg, json, 1),
        },
        None => match eva_catalog::load_catalog(None, EngineArgsPolicy::AcceptAll) {
            Ok(catalog) => {
                let entries: Vec<CatalogEntry> = catalog
                    .entries
                    .iter()
                    .map(eva_catalog::CatalogEntry::to_recommend_entry)
                    .collect();
                assumed.push(format!("catalog = built-in ({} entries)", entries.len()));
                (entries, true)
            }
            Err(err) => return emit_error(&err.to_string(), json, 1),
        },
    };

    let hardware = Hardware {
        backend,
        ram_gib,
        memory_gib,
        free_gib,
        working_set_gib,
        gpu_vendor,
        unknown: detected_hw.unknown,
        notes: detected_hw.notes,
    };

    let engine_refs: Vec<&str> = args.engines.iter().map(String::as_str).collect();
    let engine_filter = if engine_refs.is_empty() {
        None
    } else {
        Some(engine_refs.as_slice())
    };

    let recommendation = eva_recommend::recommend(&hardware, &entries, engine_filter);

    if json {
        return print_json(&RecommendOutput {
            hardware,
            detected,
            given,
            assumed,
            catalog_loaded,
            recommendation,
        });
    }

    out_line(&format!(
        "Detected: {}",
        if detected.is_empty() {
            "none".to_string()
        } else {
            detected.join("; ")
        }
    ))?;
    out_line(&format!(
        "Given:    {}",
        if given.is_empty() {
            "none".to_string()
        } else {
            given.join("; ")
        }
    ))?;
    out_line(&format!(
        "Assumed:  {}",
        if assumed.is_empty() {
            "none".to_string()
        } else {
            assumed.join("; ")
        }
    ))?;
    out_line(&format!(
        "Backend:  {} (sized for {})",
        backend_label(recommendation.backend),
        backend_label(recommendation.sizing_backend)
    ))?;
    out_line(&format!(
        "Budget:   {} GiB usable of {} GiB {} ({})",
        format_gib(recommendation.budget.usable_gib),
        format_gib(recommendation.budget.total_gib),
        memory_kind_label(recommendation.budget.kind),
        recommendation.budget.rule
    ))?;

    if let Some(pick) = &recommendation.pick {
        out_line(&format!(
            "Pick:     {} ({}, {} tokens context, fit: {})",
            style.green(&pick.entry.label),
            pick.entry.engine,
            format_commas(pick.entry.settings.context),
            fit_label(pick.sizing.fit)
        ))?;
    } else {
        out_line("Pick:     none")?;
    }

    if !recommendation.reason.is_empty() {
        out_line(&format!("Reason:   {}", recommendation.reason))?;
    }

    if !recommendation.alternatives.is_empty() {
        out_line("Alternatives:")?;
        for alt in &recommendation.alternatives {
            out_line(&format!(
                "  - {} ({}, {} tokens context, fit: {})",
                alt.entry.label,
                alt.entry.engine,
                format_commas(alt.entry.settings.context),
                fit_label(alt.sizing.fit)
            ))?;
        }
    }

    for warning in &recommendation.warnings {
        out_line(&style.yellow(&format!("Warning:  {warning}")))?;
    }

    Ok(ExitCode::SUCCESS)
}
fn backend_label(backend: Backend) -> &'static str {
    match backend {
        Backend::Cuda => "cuda",
        Backend::Vulkan => "vulkan",
        Backend::Metal => "metal",
        Backend::Cpu => "cpu",
    }
}

fn memory_kind_label(kind: MemoryKind) -> &'static str {
    match kind {
        MemoryKind::Vram => "GPU memory",
        MemoryKind::Unified => "unified memory",
        MemoryKind::Ram => "system memory",
    }
}

fn fit_label(fit: Fit) -> &'static str {
    match fit {
        Fit::Comfortable => "comfortable",
        Fit::Tight => "tight",
        Fit::Listed => "listed",
        Fit::No => "does not fit",
        Fit::Try => "tight fallback",
        Fit::Unknown => "unknown",
    }
}

fn format_gib(value: f64) -> String {
    if (value - value.round()).abs() < 1e-6 {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    }
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    const TB: f64 = 1_000_000_000_000.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.1} TB", b / TB)
    } else if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub(crate) fn plural(count: usize, singular: &str, plural_word: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural_word}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct FakeDoctorEnv {
        gcloud_path: Option<String>,
        run_result: (Option<i32>, String),
    }

    impl eva_doctor::HostEnv for FakeDoctorEnv {
        fn os(&self) -> eva_doctor::Os {
            eva_doctor::Os::Linux
        }
        fn arch(&self) -> &str {
            "x86_64"
        }
        fn run(&self, _argv: &[&str], _timeout: Duration) -> (Option<i32>, String) {
            self.run_result.clone()
        }
        fn which(&self, name: &str) -> Option<String> {
            if name == "gcloud" {
                self.gcloud_path.clone()
            } else {
                None
            }
        }
        fn read_file(&self, _path: &Path) -> Option<String> {
            None
        }
        fn is_file(&self, _path: &Path) -> bool {
            false
        }
        fn listening(&self, _port: u16) -> bool {
            false
        }
        fn local_text(&self, _port: u16, _path: &str) -> String {
            String::new()
        }
        fn env_var(&self, _name: &str) -> Option<String> {
            None
        }
        fn home_dir(&self) -> Option<PathBuf> {
            None
        }
        fn data_dir(&self) -> PathBuf {
            PathBuf::from("/tmp/eva-doctor-fake")
        }
        fn ensure_writable(&self, _dir: &Path) -> bool {
            true
        }
        fn dir_mode(&self, _dir: &Path) -> Option<u32> {
            Some(0o700)
        }
        fn free_bytes(&self, _dir: &Path) -> Option<u64> {
            Some(10 * 1024 * 1024 * 1024)
        }
    }

    #[test]
    fn google_signin_check_reports_signed_in_without_leaking_token() {
        let secret = "ya29.fake-sentinel-token-never-print";
        let env = FakeDoctorEnv {
            gcloud_path: Some("/usr/bin/gcloud".to_string()),
            run_result: (Some(0), format!("{secret}\n")),
        };
        let row = check_google_signin(&env);
        assert_eq!(row.id, "google-signin");
        assert_eq!(row.title, "Google sign-in");
        assert_eq!(row.status, DoctorStatus::Ok);
        assert!(!row.detail.contains(secret));
        assert!(!row.fix.contains(secret));
    }

    #[test]
    fn google_signin_check_reports_expired_with_renew_command() {
        let env = FakeDoctorEnv {
            gcloud_path: Some("/usr/bin/gcloud".to_string()),
            run_result: (Some(1), "ERROR: Reauthentication is needed.".to_string()),
        };
        let row = check_google_signin(&env);
        assert_eq!(row.status, DoctorStatus::Warn);
        assert!(row.detail.to_ascii_lowercase().contains("run out"));
        assert!(row.fix.contains("gcloud auth application-default login"));
        assert!(row.fix.contains("--no-launch-browser"));
    }

    #[test]
    fn google_signin_check_reports_missing_gcloud() {
        let env = FakeDoctorEnv {
            gcloud_path: None,
            run_result: (None, String::new()),
        };
        let row = check_google_signin(&env);
        assert_eq!(row.status, DoctorStatus::Fail);
        assert!(row.detail.contains("gcloud"));
        assert!(row.fix.contains("gcloud auth application-default login"));
    }

    #[test]
    fn page_reading_check_surfaces_detected_local_service_command() {
        let rows = vec![DoctorRow::ok(
            "port-firecrawl",
            "Page-crawling port",
            "The page-crawling stack is running on port 3002.",
        )];
        let detected = detected_local_page_reader(&rows);
        assert_eq!(detected, Some("http://127.0.0.1:3002"));

        // Nothing set in settings.toml (first argument) or in eva.toml (third argument).
        let no_reader = settings_cmd::DaemonWebReader::default();
        let config_path = Path::new("/home/user/.eva-runtime/eva.toml");
        let daemon = PageReadingDaemon {
            config_path,
            reader: Ok(&no_reader),
        };

        let row = check_page_reading(None, detected, &daemon);
        assert_eq!(row.id, PAGE_READING_CHECK_ID);
        assert_eq!(row.status, DoctorStatus::Ok);
        assert!(
            row.detail
                .contains("eva settings set web.reader_url http://127.0.0.1:3002"),
            "unexpected detail: {}",
            row.detail
        );

        let fallback = check_page_reading(None, None, &daemon);
        assert!(fallback.detail.contains("Using the built-in page reader"));
        assert_eq!(fallback.status, DoctorStatus::Ok);
    }

    #[test]
    fn page_reading_check_names_both_places_when_no_service_is_set() {
        // Nothing set in settings.toml or in eva.toml.
        let (settings, settings_file) = scratch_settings("none-set", None);
        let reader = daemon_reader(None);
        let daemon = PageReadingDaemon {
            config_path: Path::new(DEMO_EVA_TOML),
            reader: Ok(&reader),
        };

        // A local service is answering: the row says how to use it in each program.
        let found = check_page_reading(Some(&settings), Some(LOCAL_PAGE_READER_URL), &daemon);
        assert_eq!(found.status, DoctorStatus::Ok);
        assert!(found.fix.is_empty());
        assert_eq!(
            found.detail,
            format!(
                "A page-reading service is answering on this computer at {LOCAL_PAGE_READER_URL}, but neither Eva's own chat (eva-d) nor `eva chat`/`eva run` is set to use it (pages are read with the built-in page reader). For Eva's own chat: add `reader_url = \"{LOCAL_PAGE_READER_URL}\"` under `[web]` in {DEMO_EVA_TOML}, then restart Eva (`eva service restart`). For `eva chat` and `eva run`: eva settings set web.reader_url {LOCAL_PAGE_READER_URL}"
            )
        );

        // No service anywhere: the short row still names both places.
        let fallback = check_page_reading(Some(&settings), None, &daemon);
        assert_eq!(fallback.status, DoctorStatus::Ok);
        assert!(fallback.fix.is_empty());
        assert_eq!(
            fallback.detail,
            format!(
                "Using the built-in page reader: no page-reading service is set. To set one for `eva chat` and `eva run`: eva settings set web.reader_url <url>. For Eva's own chat (eva-d): add `reader_url` under `[web]` in {DEMO_EVA_TOML}, then restart Eva (`eva service restart`)."
            )
        );

        // Each row names the file Eva's own chat reads and the command for `eva chat`/`eva run`.
        for row in [&found, &fallback] {
            assert!(
                row.detail.contains("built-in page reader"),
                "{}",
                row.detail
            );
            assert!(row.detail.contains(DEMO_EVA_TOML), "{}", row.detail);
            assert!(row.detail.contains("`[web]`"), "{}", row.detail);
            assert!(
                row.detail.contains("eva settings set web.reader_url"),
                "{}",
                row.detail
            );
        }
        let _ = fs::remove_file(settings_file);
    }

    /// A loopback page-reading service for one test. It answers every request with the same
    /// status line and counts the requests.
    struct FakeReader {
        url: String,
        hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl FakeReader {
        fn start(status_line: &'static str) -> Self {
            use std::io::{Read, Write};
            use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
            use std::sync::Arc;

            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
            listener.set_nonblocking(true).expect("nonblocking");
            let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
            let hits = Arc::new(AtomicUsize::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let (hits_srv, stop_srv) = (Arc::clone(&hits), Arc::clone(&stop));
            let thread = std::thread::spawn(move || {
                while !stop_srv.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                            let mut buf = [0u8; 2048];
                            let _ = stream.read(&mut buf);
                            hits_srv.fetch_add(1, Ordering::SeqCst);
                            let _ = stream.write_all(
                                format!(
                                    "HTTP/1.1 {status_line}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                                )
                                .as_bytes(),
                            );
                        }
                        Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                url,
                hits,
                stop,
                thread: Some(thread),
            }
        }

        fn hits(&self) -> usize {
            self.hits.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl Drop for FakeReader {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// Settings as `eva chat` and `eva run` load them, from a scratch settings.toml that sets
    /// `web.reader_url` when `reader_url` is given. Returns the settings and the scratch file.
    fn scratch_settings(
        tag: &str,
        reader_url: Option<&str>,
    ) -> (settings_cmd::EffectiveSettings, PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = env::temp_dir().join(format!(
            "eva-cli-page-reading-{tag}-{}-{nanos}.toml",
            std::process::id()
        ));
        if let Some(url) = reader_url {
            fs::write(&path, format!("[web]\nreader_url = \"{url}\"\n")).unwrap();
        }
        let settings = settings_cmd::load_settings_from_path(
            &path,
            &settings_cmd::SettingsOverrides::default(),
        )
        .expect("load scratch settings");
        (settings, path)
    }

    fn daemon_reader(url: Option<&str>) -> settings_cmd::DaemonWebReader {
        settings_cmd::DaemonWebReader {
            reader_url: url.map(str::to_string),
            reader_key_env: None,
        }
    }

    const DEMO_EVA_TOML: &str = "/home/user/.eva-runtime/eva.toml";

    #[test]
    fn page_reading_check_same_address_in_both_files_is_asked_once() {
        let service = FakeReader::start("200 OK");
        let (settings, settings_file) = scratch_settings("same", Some(&service.url));
        // The same service, written with a closing slash in eva.toml.
        let reader = daemon_reader(Some(&format!("{}/", service.url)));
        let row = check_page_reading(
            Some(&settings),
            None,
            &PageReadingDaemon {
                config_path: Path::new(DEMO_EVA_TOML),
                reader: Ok(&reader),
            },
        );
        assert_eq!(row.status, DoctorStatus::Ok, "{}", row.detail);
        assert_eq!(
            row.detail,
            format!(
                "The page-reading service at {}/ is answering. Eva's own chat (eva-d) and `eva chat`/`eva run` are both set to use it.",
                service.url
            )
        );
        assert_eq!(service.hits(), 1, "one address is asked once");
        let _ = fs::remove_file(settings_file);
    }

    #[test]
    fn page_reading_check_reports_a_service_set_only_in_eva_toml() {
        let service = FakeReader::start("200 OK");
        let url = service.url.clone();
        let (settings, settings_file) = scratch_settings("daemon-only", None);
        let reader = daemon_reader(Some(&url));
        let daemon = PageReadingDaemon {
            config_path: Path::new(DEMO_EVA_TOML),
            reader: Ok(&reader),
        };

        // The local service found on port 3002 does not change the answer: a service is set.
        for local in [None, Some(LOCAL_PAGE_READER_URL)] {
            let row = check_page_reading(Some(&settings), local, &daemon);
            assert_eq!(row.status, DoctorStatus::Ok, "{}", row.detail);
            assert_eq!(
                row.detail,
                format!(
                    "Eva's own chat (eva-d) is set to use the page-reading service at {url} ({DEMO_EVA_TOML}); it is answering. `eva chat` and `eva run` use the built-in page reader. To use the service there too: eva settings set web.reader_url {url}"
                )
            );
            assert!(!row.detail.contains("neither Eva's own chat"));
        }
        // With no settings loaded at all, the row says nothing about `eva chat` and `eva run`.
        let row = check_page_reading(None, None, &daemon);
        assert_eq!(
            row.detail,
            format!(
                "Eva's own chat (eva-d) is set to use the page-reading service at {url} ({DEMO_EVA_TOML}); it is answering."
            )
        );
        assert_eq!(service.hits(), 3);
        let _ = fs::remove_file(settings_file);
    }

    #[test]
    fn page_reading_check_reports_a_service_set_only_in_settings_toml() {
        let service = FakeReader::start("200 OK");
        let url = service.url.clone();
        let (settings, settings_file) = scratch_settings("cli-only", Some(&url));
        let reader = daemon_reader(None);
        let row = check_page_reading(
            Some(&settings),
            None,
            &PageReadingDaemon {
                config_path: Path::new(DEMO_EVA_TOML),
                reader: Ok(&reader),
            },
        );
        assert_eq!(row.status, DoctorStatus::Ok, "{}", row.detail);
        assert_eq!(
            row.detail,
            format!(
                "`eva chat` and `eva run` use the page-reading service at {url} ({}); it is answering. Eva's own chat (eva-d) has no page-reading service set. To use the service there too: add `reader_url = \"{url}\"` under `[web]` in {DEMO_EVA_TOML}, then restart Eva (`eva service restart`).",
                settings_file.display()
            )
        );
        assert_eq!(service.hits(), 1);
        let _ = fs::remove_file(settings_file);
    }

    #[test]
    fn page_reading_check_names_both_services_when_the_files_differ() {
        let for_daemon = FakeReader::start("200 OK");
        let for_cli = FakeReader::start("200 OK");
        let (settings, settings_file) = scratch_settings("differ", Some(&for_cli.url));
        let reader = daemon_reader(Some(&for_daemon.url));
        let row = check_page_reading(
            Some(&settings),
            None,
            &PageReadingDaemon {
                config_path: Path::new(DEMO_EVA_TOML),
                reader: Ok(&reader),
            },
        );
        assert_eq!(row.status, DoctorStatus::Ok, "{}", row.detail);
        assert!(row.fix.is_empty());
        assert_eq!(
            row.detail,
            format!(
                "Eva's own chat (eva-d) is set to use the page-reading service at {} ({DEMO_EVA_TOML}); it is answering. `eva chat` and `eva run` use the one at {} ({}); it is answering.",
                for_daemon.url,
                for_cli.url,
                settings_file.display()
            )
        );
        assert_eq!((for_daemon.hits(), for_cli.hits()), (1, 1));
        let _ = fs::remove_file(settings_file);
    }

    #[test]
    fn page_reading_check_warns_when_one_of_two_services_does_not_answer() {
        let for_daemon = FakeReader::start("500 Internal Server Error");
        let for_cli = FakeReader::start("200 OK");
        let (settings, settings_file) = scratch_settings("one-down", Some(&for_cli.url));
        let reader = daemon_reader(Some(&for_daemon.url));
        let daemon = PageReadingDaemon {
            config_path: Path::new(DEMO_EVA_TOML),
            reader: Ok(&reader),
        };
        let row = check_page_reading(Some(&settings), None, &daemon);
        assert_eq!(row.status, DoctorStatus::Warn, "{}", row.detail);
        assert!(
            row.detail.contains(&format!(
                "at {} ({DEMO_EVA_TOML}); it returned HTTP 500.",
                for_daemon.url
            )),
            "{}",
            row.detail
        );
        assert!(
            row.detail.contains(&format!(
                "the one at {} ({}); it is answering.",
                for_cli.url,
                settings_file.display()
            )),
            "{}",
            row.detail
        );
        // The fix is for the file that names the silent service.
        assert!(row.fix.contains(DEMO_EVA_TOML), "{}", row.fix);
        assert!(row.fix.contains("eva service restart"), "{}", row.fix);
        assert!(!row.fix.contains("eva settings unset"), "{}", row.fix);
        let _ = fs::remove_file(settings_file);

        // The other way round: the service in settings.toml refuses the key.
        let for_daemon = FakeReader::start("200 OK");
        let for_cli = FakeReader::start("401 Unauthorized");
        let (settings, settings_file) = scratch_settings("one-refuses", Some(&for_cli.url));
        let reader = daemon_reader(Some(&for_daemon.url));
        let daemon = PageReadingDaemon {
            config_path: Path::new(DEMO_EVA_TOML),
            reader: Ok(&reader),
        };
        let row = check_page_reading(Some(&settings), None, &daemon);
        assert_eq!(row.status, DoctorStatus::Warn, "{}", row.detail);
        assert!(
            row.detail.contains("it rejected the request (HTTP 401)."),
            "{}",
            row.detail
        );
        assert!(row.fix.contains("web.reader_key_env"), "{}", row.fix);
        assert!(!row.fix.contains(DEMO_EVA_TOML), "{}", row.fix);
        let _ = fs::remove_file(settings_file);
    }

    #[test]
    fn page_reading_check_warns_when_the_only_service_does_not_answer() {
        // Set in eva.toml only: the fix names that file, and no "use it there too" advice.
        let service = FakeReader::start("503 Service Unavailable");
        let reader = daemon_reader(Some(&service.url));
        let row = check_page_reading(
            None,
            None,
            &PageReadingDaemon {
                config_path: Path::new(DEMO_EVA_TOML),
                reader: Ok(&reader),
            },
        );
        assert_eq!(row.status, DoctorStatus::Warn, "{}", row.detail);
        assert!(
            row.detail.contains("it returned HTTP 503."),
            "{}",
            row.detail
        );
        assert!(!row.detail.contains("To use the service there too"));
        assert!(row.fix.contains(DEMO_EVA_TOML), "{}", row.fix);

        // Set in settings.toml only: the fix is the settings command.
        let (settings, settings_file) = scratch_settings("cli-down", Some(&service.url));
        let reader = daemon_reader(None);
        let row = check_page_reading(
            Some(&settings),
            None,
            &PageReadingDaemon {
                config_path: Path::new(DEMO_EVA_TOML),
                reader: Ok(&reader),
            },
        );
        assert_eq!(row.status, DoctorStatus::Warn, "{}", row.detail);
        assert!(
            row.detail.contains("it returned HTTP 503."),
            "{}",
            row.detail
        );
        assert!(!row.detail.contains("To use the service there too"));
        assert!(
            row.fix.contains("eva settings unset web.reader_url"),
            "{}",
            row.fix
        );
        let _ = fs::remove_file(settings_file);
    }

    #[test]
    fn page_reading_check_warns_when_eva_toml_cannot_be_read() {
        let row = check_page_reading(
            None,
            Some(LOCAL_PAGE_READER_URL),
            &PageReadingDaemon {
                config_path: Path::new(DEMO_EVA_TOML),
                reader: Err("The file is not valid TOML."),
            },
        );
        assert_eq!(row.id, PAGE_READING_CHECK_ID);
        assert_eq!(row.status, DoctorStatus::Warn);
        assert!(
            row.detail.contains("The file is not valid TOML."),
            "{}",
            row.detail
        );
        assert!(!row.detail.contains("built-in"), "{}", row.detail);
        assert!(row.fix.contains(DEMO_EVA_TOML), "{}", row.fix);
    }

    #[test]
    fn format_bytes_uses_decimal_units_with_one_decimal_place() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(999), "999 B");
        assert_eq!(format_bytes(1_000), "1.0 KB");
        assert_eq!(format_bytes(1_500), "1.5 KB");
        assert_eq!(format_bytes(250_000_000), "250.0 MB");
        assert_eq!(format_bytes(7_500_000_000), "7.5 GB");
        assert_eq!(format_bytes(1_250_000_000_000), "1.2 TB");
    }

    #[test]
    fn resolve_eva_data_dir_unifies_runtime_with_legacy_fallback() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = env::temp_dir().join(format!(
            "eva-cli-data-dir-{}-{nanos}",
            std::process::id()
        ));
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();

        // Explicit EVA_HOME always wins.
        let explicit = root.join("explicit-home");
        assert_eq!(
            resolve_eva_data_dir(Some(explicit.as_os_str()), Some(&home)),
            explicit
        );

        // Fresh home defaults to ~/.eva-runtime.
        assert_eq!(
            resolve_eva_data_dir(None, Some(&home)),
            home.join(".eva-runtime")
        );

        // Legacy fallback to ~/.eva when only ~/.eva holds integrations.json.
        fs::create_dir_all(home.join(".eva")).unwrap();
        fs::write(home.join(".eva").join(eva_plugins::STORE_FILE), "{}").unwrap();
        assert_eq!(resolve_eva_data_dir(None, Some(&home)), home.join(".eva"));

        // Once ~/.eva-runtime holds a store file, ~/.eva-runtime wins.
        fs::create_dir_all(home.join(".eva-runtime")).unwrap();
        fs::write(
            home.join(".eva-runtime").join(eva_plugins::STORE_FILE),
            "{}",
        )
        .unwrap();
        assert_eq!(
            resolve_eva_data_dir(None, Some(&home)),
            home.join(".eva-runtime")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn grouped_help_and_help_all_cover_every_subcommand() {
        let cmd = Cli::command();
        let listed: std::collections::BTreeSet<&str> = COMMAND_GROUPS
            .iter()
            .flat_map(|g| g.commands.iter().map(|c| c.name))
            .collect();
        let help_all = render_help_all();

        for sub in cmd.get_subcommands() {
            if sub.is_hide_set() {
                continue;
            }
            let name = sub.get_name();
            assert!(
                listed.contains(name),
                "subcommand '{name}' is missing from COMMAND_GROUPS"
            );
            assert!(
                GROUPED_COMMANDS_HELP.contains(&format!("  {name} ")),
                "subcommand '{name}' is missing from GROUPED_COMMANDS_HELP"
            );
            assert!(
                help_all.contains(&format!("  {name} ")),
                "subcommand '{name}' is missing from render_help_all()"
            );
        }

        for group in COMMAND_GROUPS {
            assert!(GROUPED_COMMANDS_HELP.contains(group.heading));
            for entry in group.commands {
                let lower = entry.summary.to_ascii_lowercase();
                for jargon in ["lane", "tier", "endpoint", "harness", "profile"] {
                    assert!(
                        !lower.contains(jargon),
                        "help summary for '{}' should avoid jargon '{jargon}': {}",
                        entry.name,
                        entry.summary
                    );
                }
            }
        }
    }
}

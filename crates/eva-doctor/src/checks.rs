use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::env::{first_line, quote_path, CommandOutcome, HostEnv};
use crate::settings::{hide_values, last_good_path, path_in_use, problem_with, SettingsProblem};
use crate::{Os, Row, Status};

/// Maximum time allowed for checking whether Google application-default credentials work.
pub const GOOGLE_SIGNIN_TIMEOUT: Duration = Duration::from_secs(10);

const GOOGLE_SIGNIN_REAUTH_FIX: &str = "Sign in again: gcloud auth application-default login \
    (on a computer without a screen: gcloud auth application-default login --no-launch-browser)";
const GOOGLE_SIGNIN_FIRST_FIX: &str = "Sign in with: gcloud auth application-default login \
    (on a computer without a screen: gcloud auth application-default login --no-launch-browser)";
const GOOGLE_SIGNIN_INSTALL_FIX: &str = "Install Google's gcloud CLI, then run: \
    gcloud auth application-default login \
    (on a computer without a screen: gcloud auth application-default login --no-launch-browser)";

pub(crate) const TOKEN_FILE_NAME: &str = "secrets.env";
/// `eva-signin-openai` keeps Eva's own ChatGPT sign-ins there.
pub(crate) const CHATGPT_FOLDER: &str = "chatgpt";
pub(crate) const SETTINGS_FILE: &str = "eva.toml";
const WSL_SMI: &str = "/usr/lib/wsl/lib/nvidia-smi";
const GIT_FIX: &str = "Install Git, which every agent uses to inspect and change projects.";
const DEFAULT_MODEL_PORT: u16 = 10532;
const FIRECRAWL_PORT: u16 = 3002;
const PQ_KEX_ALGORITHMS: &[&str] = &["mlkem768x25519-sha256", "sntrup761x25519-sha512"];
const SSH_KEX_FIX: &str =
    "Update OpenSSH to a newer version that supports post-quantum hybrid key exchange.";

fn vault_fix(os: Os) -> &'static str {
    match os {
        Os::Linux => {
            "Install and unlock GNOME Keyring or KWallet, then restart Eva; \
             until then pass API keys as environment variables."
        }
        Os::Darwin => "Unlock the login keychain in Keychain Access, then restart Eva.",
        Os::Windows => {
            "Sign in with a regular Windows account so Credential Manager is available, \
             then restart Eva."
        }
    }
}

fn ssh_fix(os: Os) -> &'static str {
    match os {
        Os::Windows => {
            "Install the OpenSSH Client optional feature from Windows Settings, \
             then restart Eva."
        }
        Os::Linux => "Install openssh-client with your package manager.",
        Os::Darwin => "Reinstall the macOS command line tools with: xcode-select --install",
    }
}

fn cli_install_fix(name: &str) -> String {
    let page = match name {
        "OMP" | "Pi" => return format!(
            "To add {name}, open First steps → Set up OMP or Pi on the computer running Eva."
        ),
        "Claude Code" => "the Anthropic Claude Code install page",
        "Codex" => "the OpenAI Codex install page",
        "Hermes" => "the Hermes install page",
        "opencode" => "the opencode install page",
        "Antigravity" => "the Antigravity install page",
        _ => {
            return format!(
                "Install {name} from its vendor's install page if you want to use it."
            );
        }
    };
    format!("Install {name} from {page} if you want to use it.")
}

fn inside(path: &Path, folder: &Path) -> bool {
    path == folder || path.starts_with(folder)
}

/// Check data folder writability, permissions, iCloud sync location (macOS), and free space.
pub fn check_data_dir(env: &dyn HostEnv) -> Row {
    let title = "Data folder";
    let data = env.data_dir();
    let data_str = data.to_string_lossy();

    if !env.ensure_writable(&data) {
        if env.is_kept_out(&data) {
            return Row::new(
                "data-dir",
                title,
                Status::Warn,
                format!("Eva may not write into {data_str} now, although the folder itself is fine. The program that started her keeps her in a closed room (sandbox)."),
                "Run this command outside of the sandbox.",
            );
        }
        return Row::new(
            "data-dir",
            title,
            Status::Fail,
            format!("{data_str} is missing or not writable."),
            "Make that folder writable, or set EVA_HOME to a folder you own.",
        );
    }

    if env.os() != Os::Windows {
        if let Some(mode) = env.dir_mode(&data) {
            if mode & 0o077 != 0 {
                return Row::new(
                    "data-dir",
                    title,
                    Status::Warn,
                    format!("Other accounts on this computer can read {data_str}."),
                    format!("Run: chmod 700 {}", quote_path(&data_str, env.os())),
                );
            }
        }
        let chatgpt = data.join(CHATGPT_FOLDER);
        if env.dir_mode(&chatgpt).is_some_and(|mode| mode & 0o077 != 0) {
            let folder = chatgpt.to_string_lossy();
            return Row::new(
                "data-dir",
                title,
                Status::Warn,
                format!("Other accounts on this computer can open the folder of your ChatGPT sign-ins at {folder}."),
                format!("Run: chmod 700 {}", quote_path(&folder, env.os())),
            );
        }
        let token_file = data.join(TOKEN_FILE_NAME);
        if let Some(mode) = env.file_mode(&token_file) {
            if mode & 0o077 != 0 {
                let token_str = token_file.to_string_lossy();
                return Row::new(
                    "data-dir",
                    title,
                    Status::Warn,
                    format!(
                        "Other accounts on this computer can read the sign-in token file at {token_str}."
                    ),
                    format!("Run: chmod 600 {}", quote_path(&token_str, env.os())),
                );
            }
        }
    }

    if env.os() == Os::Darwin {
        if let Some(home) = env.home_dir() {
            let desktop = home.join("Desktop");
            let documents = home.join("Documents");
            if inside(&data, &desktop) || inside(&data, &documents) {
                return Row::new(
                    "data-dir",
                    title,
                    Status::Warn,
                    format!(
                        "{data_str} is inside a folder that iCloud Drive can sync, \
                         including keys and model files."
                    ),
                    "Move Eva's data folder out of Desktop and Documents, or set EVA_HOME \
                     to \"~/Library/Application Support/Eva\".",
                );
            }
        }
    }

    if let Some(free_bytes) = env.free_bytes(&data) {
        let free_gib = free_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        if free_gib < 5.0 {
            return Row::new(
                "data-dir",
                title,
                Status::Warn,
                format!("Only {free_gib:.1} GiB free at {data_str}."),
                "Free some disk space before downloading models.",
            );
        }
        return Row::ok("data-dir", title, format!("{data_str} · {free_gib:.0} GiB free"));
    }

    Row::ok("data-dir", title, data_str.into_owned())
}

/// Add up the separate project copies that Work sessions left in `<data>/worktrees`.
pub fn check_work_copies(env: &dyn HostEnv) -> Row {
    const MANY_BYTES: u64 = 5_000_000_000;
    let title = "Work copies";
    let folder = env.data_dir().join("worktrees");
    let total = env.folder_total(&folder);
    if total.folders == 0 {
        return Row::ok("work-copies", title, "No Work session left a separate project copy.");
    }
    let count = format!("{} {}", total.folders, if total.folders == 1 { "copy" } else { "copies" });
    let size = if total.bytes < 1_000_000 {
        "less than 1 MB".to_string()
    } else if total.bytes < 1_000_000_000 {
        format!("{} MB", total.bytes / 1_000_000)
    } else {
        format!("{:.1} GB", total.bytes as f64 / 1e9)
    };
    let more = if total.complete { "" } else { "more than " };
    let detail = format!("{count} using {more}{size} in {}.", folder.display());
    if total.bytes < MANY_BYTES && total.complete {
        return Row::ok("work-copies", title, detail);
    }
    Row::new(
        "work-copies",
        title,
        Status::Warn,
        detail,
        "Open Work and choose Work copies to see what is in each one and remove those you no longer need.",
    )
}

/// Check OS credential vault availability without opening or reading secrets.
pub fn check_vault(env: &dyn HostEnv) -> Row {
    let title = "Credential vault";
    let info = env.probe_vault();
    let kind = info.kind;
    let insecure = kind.contains(".fail.")
        || kind.contains(".null.")
        || kind.to_ascii_lowercase().contains("plaintext");
    if insecure {
        return Row::new(
            "vault",
            title,
            Status::Fail,
            format!("No secure credential vault is available ({kind})."),
            vault_fix(env.os()),
        );
    }
    let name = if info.name.is_empty() {
        kind
    } else {
        info.name
    };
    Row::ok("vault", title, format!("{name} (not opened by this check)"))
}

fn check_apple_gpu(env: &dyn HostEnv) -> Row {
    let (code, text) = env.run(
        &["/usr/sbin/sysctl", "-n", "machdep.cpu.brand_string"],
        Duration::from_secs(2),
    );
    let chip = if code == Some(0) && !text.is_empty() {
        first_line(&text).to_string()
    } else {
        "Apple Silicon".to_string()
    };

    let (code, text) = env.run(
        &["/usr/sbin/sysctl", "-n", "hw.memsize"],
        Duration::from_secs(2),
    );
    let memory = if code == Some(0) {
        if let Ok(bytes) = text.trim().parse::<u64>() {
            let gib = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            format!(" with {gib:.0} GiB unified memory")
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    Row::ok("gpu", "GPU", format!("{chip}{memory} (Metal)"))
}

fn parse_vulkan_devices(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in text.lines() {
        if let Some(pos) = line.find("deviceName") {
            let rest = &line[pos + "deviceName".len()..];
            let trimmed = rest.trim_start();
            if let Some(after_eq) = trimmed.strip_prefix('=') {
                let name = after_eq.trim();
                if !name.is_empty() {
                    names.push(name.to_string());
                }
            }
        }
    }
    names
}

/// Check GPU availability (Apple Silicon Metal, NVIDIA, Vulkan, or CPU fallback).
pub fn check_gpu(env: &dyn HostEnv) -> Row {
    let title = "GPU";
    if env.os() == Os::Darwin && env.arch() == "arm64" {
        return check_apple_gpu(env);
    }

    let smi = env.which("nvidia-smi").or_else(|| {
        if env.is_file(Path::new(WSL_SMI)) {
            Some(WSL_SMI.to_string())
        } else {
            None
        }
    });

    if let Some(smi) = smi {
        let query = "--query-gpu=name,driver_version,memory.total";
        let (code, text) = env.run(
            &[&smi, query, "--format=csv,noheader"],
            Duration::from_secs(5),
        );
        if code == Some(0) && !text.is_empty() {
            let line = first_line(&text);
            let detail = if line.to_ascii_lowercase().starts_with("nvidia") {
                line.to_string()
            } else {
                format!("NVIDIA {line}")
            };
            return Row::ok("gpu", title, detail);
        }
        return Row::new(
            "gpu",
            title,
            Status::Fail,
            "nvidia-smi cannot reach the NVIDIA driver.",
            "Reinstall or update the NVIDIA driver, then restart the computer.",
        );
    }

    if let Some(vulkan) = env.which("vulkaninfo") {
        let (_, text) = env.run(&[&vulkan, "--summary"], Duration::from_secs(8));
        let names = parse_vulkan_devices(&text);
        let real: Vec<&String> = names
            .iter()
            .filter(|n| {
                let lower = n.to_ascii_lowercase();
                !lower.contains("llvmpipe") && !lower.contains("swiftshader")
            })
            .collect();
        if let Some(first_real) = real.first() {
            return Row::ok("gpu", title, format!("Vulkan device: {first_real}"));
        }
        if !names.is_empty() {
            return Row::new(
                "gpu",
                title,
                Status::Warn,
                "Only a software Vulkan device was found.",
                "Install your GPU vendor's driver, or keep using the CPU build, \
                 a hosted API or an attached server.",
            );
        }
    }

    Row::new(
        "gpu",
        title,
        Status::Warn,
        "No GPU was detected, so local models run on the CPU.",
        "Install your GPU driver (on Linux also vulkan-tools for AMD or Intel), \
         or use a hosted API or an attached server.",
    )
}

fn check_git(env: &dyn HostEnv) -> Row {
    let git = env.which("git");
    let shim = env.os() == Os::Darwin && git.as_deref() == Some("/usr/bin/git");
    let missing_devtools = shim
        && env
            .run(&["/usr/bin/xcode-select", "-p"], Duration::from_secs(3))
            .0
            != Some(0);
    let Some(git) = git else {
        return Row::new("git", "Git", Status::Warn, "Git was not found.", GIT_FIX);
    };
    if missing_devtools {
        return Row::new("git", "Git", Status::Warn, "Git was not found.", GIT_FIX);
    }
    let (code, text) = env.run(&[&git, "--version"], Duration::from_secs(5));
    let line = first_line(&text);
    if code != Some(0) {
        let detail = if line.is_empty() {
            format!("Git at {git} failed to run.")
        } else {
            format!("Git at {git} failed to run: {line}")
        };
        return Row::new("git", "Git", Status::Warn, detail, GIT_FIX);
    }
    let detail = if line.is_empty() {
        format!("Git is available at {git}.")
    } else {
        line.to_string()
    };
    Row::ok("git", "Git", detail)
}

/// Check installed agent CLIs, overall agent summary, and Git.
pub fn check_clis(env: &dyn HostEnv) -> Vec<Row> {
    let found = env.agent_inventory();
    let mut rows = Vec::with_capacity(found.len() + 2);

    for item in &found {
        let ident = format!("cli-{}", item.name.to_ascii_lowercase().replace(' ', "-"));
        if !item.installed {
            rows.push(Row::new(
                ident,
                &item.name,
                Status::Skip,
                "Not installed.",
                cli_install_fix(&item.name),
            ));
        } else if !item.error.is_empty() {
            rows.push(Row::new(
                ident,
                &item.name,
                Status::Warn,
                format!("Installed at {}, but failed to run: {}", item.path, item.error),
                format!("Fix or reinstall {}, then run `eva doctor` again.", item.name),
            ));
        } else if item.on_path {
            let version = if item.version.is_empty() {
                "version unknown"
            } else {
                &item.version
            };
            rows.push(Row::ok(
                ident,
                &item.name,
                format!("{version} at {}", item.path),
            ));
        } else {
            let folder = Path::new(&item.path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let fix = if item.hint.is_empty() {
                format!("Add \"{folder}\" to your PATH to use it in your own terminals.")
            } else {
                item.hint.clone()
            };
            rows.push(Row::new(
                ident,
                &item.name,
                Status::Warn,
                format!(
                    "Installed at {}, outside the PATH of your terminals.",
                    item.path
                ),
                fix,
            ));
        }
    }

    let count = found.iter().filter(|item| item.installed).count();
    if count > 0 {
        rows.push(Row::ok(
            "agents",
            "Agent programs",
            format!("{count} of {} installed.", found.len()),
        ));
    } else {
        rows.push(Row::new(
            "agents",
            "Agent programs",
            Status::Skip,
            "None installed. Eva Native works without one.",
            "To add one, open First steps → Set up OMP or Pi.",
        ));
    }

    rows.push(check_git(env));
    rows
}

fn default_model_port() -> u16 {
    DEFAULT_MODEL_PORT
}

#[derive(Debug, Deserialize)]
struct ServeRecord {
    pid: u32,
    #[serde(default)]
    process_start_id: String,
    #[serde(default)]
    process_program: String,
    #[serde(default)]
    started_at: u64,
    #[serde(default = "default_model_port")]
    port: u16,
    #[serde(default)]
    model_id: String,
}

fn server_running(env: &dyn HostEnv, record: &ServeRecord) -> Result<bool, &'static str> {
    let Some(identity) = env.try_process_identity(record.pid)? else {
        return Ok(false);
    };
    if env.os() == Os::Windows {
        // Older records may have lost non-ASCII path characters in PowerShell.
        // A different spelling alone cannot establish that the PID was reused.
        if record.process_start_id.is_empty() || record.process_program.is_empty()
            || (identity.start_id == record.process_start_id && identity.program != record.process_program)
        {
            return Err("The record does not identify the running program. Eva left it alone.");
        }
    }
    Ok(identity.pid == record.pid
        && !record.process_start_id.is_empty()
        && identity.start_id == record.process_start_id
        && !record.process_program.is_empty()
        && identity.program == record.process_program)
}

fn format_unix_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    // Howard Hinnant's civil_from_days algorithm (1970-01-01 = day 0).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!("{year:04}-{m:02}-{d:02} {hour:02}:{minute:02}:{second:02} UTC")
}

/// The same moment as `20261221-161523`, for file names.
pub(crate) fn compact_utc(secs: u64) -> String {
    let digits: String = format_unix_utc(secs).chars().filter(char::is_ascii_digit).collect();
    format!("{}-{}", &digits[..8], &digits[8..])
}

/// The record of a model server that is certainly no longer running, or the reason why Eva
/// cannot be sure of that.
pub(crate) fn stale_serve_record(env: &dyn HostEnv) -> Result<PathBuf, String> {
    let path = env.data_dir().join("run").join("serve.json");
    let Some(raw) = env.read_file(&path).filter(|raw| !raw.trim().is_empty()) else {
        return Err("Another program uses that port. Eva does not stop other programs.".to_string());
    };
    let Ok(record) = serde_json::from_str::<ServeRecord>(&raw) else {
        return Err(
            "The model server record cannot be read, so Eva cannot tell whether that server still runs. Run `eva serve stop`."
                .to_string(),
        );
    };
    if server_running(env, &record)? {
        return Err("Eva's model server is running. A repair does not stop it.".to_string());
    }
    let port = if record.port > 0 { record.port } else { DEFAULT_MODEL_PORT };
    if env.listening(port) {
        return Err(format!(
            "Something still answers on port {port}, so Eva leaves the record alone. Run `eva serve stop` if that is not your model server."
        ));
    }
    Ok(path)
}

/// Check the model server port and the port of Firecrawl.
pub fn check_ports(env: &dyn HostEnv) -> Vec<Row> {
    let record_path = env.data_dir().join("run").join("serve.json");
    let model = match env.read_file(&record_path) {
        Some(raw) if !raw.trim().is_empty() => match serde_json::from_str::<ServeRecord>(&raw) {
            Ok(rec) => {
                let port = if rec.port > 0 {
                    rec.port
                } else {
                    DEFAULT_MODEL_PORT
                };
                let model_name = if rec.model_id.trim().is_empty() {
                    "a local model"
                } else {
                    rec.model_id.trim()
                };
                let live = server_running(env, &rec);
                if let Err(why) = live {
                    Row::new("port-model", "Model port", Status::Warn, why, "Run the check again.")
                } else if live == Ok(true) {
                    let since = format_unix_utc(rec.started_at);
                    if env.listening(port) {
                        Row::ok(
                            "port-model",
                            "Model port",
                            format!("Eva is serving {model_name} on port {port} (since {since})."),
                        )
                    } else {
                        Row::new(
                            "port-model",
                            "Model port",
                            Status::Warn,
                            format!(
                                "Eva's server for {model_name} (PID {}) is running, \
                                 but port {port} is not listening.",
                                rec.pid
                            ),
                            "Wait a moment for it to finish starting, or run `eva serve stop`.",
                        )
                    }
                } else if env.listening(port) {
                    Row::new(
                        "port-model",
                        "Model port",
                        Status::Warn,
                        format!(
                            "Server record for {model_name} on port {port} is stale \
                             (process {} is gone), and another program is listening on port {port}.",
                            rec.pid
                        ),
                        format!(
                            "Run `eva serve stop` to clear the stale record, \
                             `eva endpoints http://127.0.0.1:{port}` to see what is listening, \
                             or `eva serve --port N` to use another port."
                        ),
                    )
                } else {
                    Row::new(
                        "port-model",
                        "Model port",
                        Status::Warn,
                        format!(
                            "Server record for {model_name} on port {port} is stale \
                             (process {} is gone).",
                            rec.pid
                        ),
                        "Run `eva serve stop` to clear the stale record.",
                    )
                }
            }
            Err(_) => {
                let port = DEFAULT_MODEL_PORT;
                if env.listening(port) {
                    Row::new(
                        "port-model",
                        "Model port",
                        Status::Warn,
                        format!(
                            "Server record at {} is stale or unreadable, \
                             and another program is listening on port {port}.",
                            record_path.display()
                        ),
                        format!(
                            "Run `eva serve stop` to clear the stale record, \
                             `eva endpoints http://127.0.0.1:{port}` to see what is listening, \
                             or `eva serve --port N` to use another port."
                        ),
                    )
                } else {
                    Row::new(
                        "port-model",
                        "Model port",
                        Status::Warn,
                        format!(
                            "Server record at {} is stale or unreadable.",
                            record_path.display()
                        ),
                        "Run `eva serve stop` to clear the stale record.",
                    )
                }
            }
        },
        _ => {
            let port = DEFAULT_MODEL_PORT;
            if env.model_port_owned(port) {
                Row::ok(
                    "port-model",
                    "Model port",
                    format!("Eva's model server is listening on port {port}."),
                )
            } else if env.listening(port) {
                Row::new(
                    "port-model",
                    "Model port",
                    Status::Warn,
                    format!("Port {port} is used by another program."),
                    format!(
                        "Run `eva endpoints http://127.0.0.1:{port}` to see what is listening \
                         there, or `eva serve --port N` to use another port."
                    ),
                )
            } else {
                Row::ok(
                    "port-model",
                    "Model port",
                    format!("Port {port} is free. Run `eva serve` to start a local model server."),
                )
            }
        }
    };
    let crawl_title = "Firecrawl port";
    let crawl = if !env.listening(FIRECRAWL_PORT) {
        Row::ok("port-firecrawl", crawl_title, "Port 3002 is free.")
    } else if env.local_text(FIRECRAWL_PORT, "/").contains("Firecrawl") {
        Row::ok(
            "port-firecrawl",
            crawl_title,
            "Firecrawl is running on port 3002.",
        )
    } else {
        Row::new(
            "port-firecrawl",
            crawl_title,
            Status::Skip,
            "Port 3002 is used by another program. Only Firecrawl needs it.",
            "Stop that program before you turn on Firecrawl.",
        )
    };

    vec![model, crawl]
}

/// Check Docker CLI, daemon reachability, and Compose v2.
pub fn check_docker(env: &dyn HostEnv) -> Row {
    let Some(exe) = env.which("docker") else {
        if env.wsl_docker() {
            return Row::ok(
                "docker",
                "Docker",
                "Docker runs inside the WSL distribution.",
            );
        }
        return Row::new(
            "docker",
            "Docker",
            Status::Skip,
            "Not installed; only Firecrawl and the sandbox need it.",
            "",
        );
    };

    let (code, text) = env.run(
        &[&exe, "info", "--format", "{{.ServerVersion}}"],
        Duration::from_secs(8),
    );
    if code == Some(0) {
        let (compose_code, _) = env.run(&[&exe, "compose", "version"], Duration::from_secs(8));
        if compose_code == Some(0) {
            return Row::ok("docker", "Docker", "Docker and Compose v2 answer.");
        }
        return Row::new(
            "docker",
            "Docker",
            Status::Skip,
            "Installed, but it does not answer. Only Firecrawl and the sandbox need it.",
            "Docker Compose v2 is missing; install the Docker Compose plugin from the Docker \
             install page or your package manager, then retry.",
        );
    }

    if text.to_ascii_lowercase().contains("permission denied") {
        return Row::new(
            "docker",
            "Docker",
            Status::Skip,
            "Installed, but it does not answer. Only Firecrawl and the sandbox need it.",
            "Your account cannot use the Docker socket; run \"sudo usermod -aG docker $USER\", \
             sign out and back in, then retry (that group has root-level access).",
        );
    }

    if env.os() == Os::Windows && env.wsl_docker() {
        return Row::ok("docker", "Docker", "Docker and Compose v2 answer.");
    }

    Row::new(
        "docker",
        "Docker",
        Status::Skip,
        "Installed, but it does not answer. Only Firecrawl and the sandbox need it.",
        if env.os() == Os::Linux {
            "Start Docker, then check again. Run: sudo systemctl start docker"
        } else {
            "Start Docker Desktop, then check again."
        },
    )
}

/// Check local OpenSSH client and ssh-keygen availability.
pub fn check_ssh(env: &dyn HostEnv) -> Row {
    let title = "SSH client";
    let Some(ssh) = env.which("ssh") else {
        return Row::new(
            "ssh",
            title,
            Status::Warn,
            "ssh was not found; SSH machines are unavailable.",
            ssh_fix(env.os()),
        );
    };
    if env.which("ssh-keygen").is_none() {
        return Row::new(
            "ssh",
            title,
            Status::Warn,
            "ssh-keygen was not found; pairing a machine needs it.",
            ssh_fix(env.os()),
        );
    }
    let (_, text) = env.run(&[&ssh, "-V"], Duration::from_secs(5));
    let line = first_line(&text);
    let detail = if line.is_empty() {
        "ssh is available.".to_string()
    } else {
        line.to_string()
    };
    Row::ok("ssh", title, detail)
}

/// Check whether the local OpenSSH client offers a post-quantum hybrid key exchange.
///
/// Runs only `ssh -Q kex` and `ssh -V`; never connects anywhere.
pub fn check_ssh_kex(env: &dyn HostEnv) -> Row {
    let title = "SSH key exchange";
    let Some(ssh) = env.which("ssh") else {
        return Row::new(
            "ssh_kex",
            title,
            Status::Warn,
            "ssh was not found, so key exchange support could not be checked.",
            SSH_KEX_FIX,
        );
    };

    let (kex_code, kex_text) = env.run(&[&ssh, "-Q", "kex"], Duration::from_secs(5));
    let (_, ver_text) = env.run(&[&ssh, "-V"], Duration::from_secs(5));
    let version = first_line(&ver_text);

    let offered: Vec<&str> = if kex_code == Some(0) {
        PQ_KEX_ALGORITHMS
            .iter()
            .copied()
            .filter(|alg| kex_text.lines().any(|line| line.trim() == *alg))
            .collect()
    } else {
        Vec::new()
    };

    if !offered.is_empty() {
        let algs = offered.join(", ");
        let detail = if version.is_empty() {
            format!("Post-quantum hybrid key exchange available: {algs}.")
        } else {
            format!("{algs} ({version})")
        };
        return Row::ok("ssh_kex", title, detail);
    }

    let detail = if version.is_empty() {
        "OpenSSH does not offer a post-quantum hybrid key exchange.".to_string()
    } else {
        format!("OpenSSH does not offer a post-quantum hybrid key exchange ({version}).")
    };
    Row::new("ssh_kex", title, Status::Warn, detail, SSH_KEX_FIX)
}

/// Check whether HTTP/HTTPS/ALL proxy settings exclude loopback addresses.
pub fn check_proxy(env: &dyn HostEnv) -> Row {
    let title = "Proxy and loopback";
    let has_proxy = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"].iter().any(|name| {
        let lower = name.to_ascii_lowercase();
        env.env_var(name).is_some_and(|v| !v.is_empty())
            || env.env_var(&lower).is_some_and(|v| !v.is_empty())
    });

    if !has_proxy {
        return Row::ok("proxy", title, "No proxy is configured.");
    }

    let skipped = format!(
        "{},{}",
        env.env_var("NO_PROXY").unwrap_or_default(),
        env.env_var("no_proxy").unwrap_or_default()
    );
    if skipped.contains('*') || (skipped.contains("127.0.0.1") && skipped.contains("localhost")) {
        return Row::ok("proxy", title, "Loopback addresses bypass the proxy.");
    }

    Row::new(
        "proxy",
        title,
        Status::Warn,
        "A proxy is set and loopback addresses are not excluded.",
        "Add 127.0.0.1,localhost to NO_PROXY before starting Eva.",
    )
}

/// Result of probing Google application-default credentials without making a model request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoogleSignInState {
    Working,
    RunOut,
    NotSaved,
    MissingGcloudNoFile,
    MissingGcloudWithFile,
    TimedOut,
    OtherError,
}

fn has_saved_adc_file(env: &dyn HostEnv) -> bool {
    if let Some(explicit) = env.env_var("GOOGLE_APPLICATION_CREDENTIALS") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return env.is_file(Path::new(trimmed));
        }
    }
    if let Some(cfg_dir) = env.env_var("CLOUDSDK_CONFIG") {
        let trimmed = cfg_dir.trim();
        if !trimmed.is_empty() {
            return env.is_file(&PathBuf::from(trimmed).join("application_default_credentials.json"));
        }
    }
    if env.os() == Os::Windows {
        if let Some(appdata) = env.env_var("APPDATA") {
            let trimmed = appdata.trim();
            if !trimmed.is_empty() {
                return env.is_file(
                    &PathBuf::from(trimmed)
                        .join("gcloud")
                        .join("application_default_credentials.json"),
                );
            }
        }
    }
    if let Some(home) = env.home_dir() {
        return env.is_file(
            &home
                .join(".config")
                .join("gcloud")
                .join("application_default_credentials.json"),
        );
    }
    false
}

/// Probe whether Google application-default credentials can still produce access.
///
/// Discards stdout so the access token is never read, logged, or kept.
pub fn probe_google_signin(env: &dyn HostEnv) -> GoogleSignInState {
    let Some(gcloud) = env.which("gcloud") else {
        return if has_saved_adc_file(env) {
            GoogleSignInState::MissingGcloudWithFile
        } else {
            GoogleSignInState::MissingGcloudNoFile
        };
    };

    let outcome = env.run_discard_stdout(
        &[&gcloud, "auth", "application-default", "print-access-token"],
        GOOGLE_SIGNIN_TIMEOUT,
    );
    match outcome {
        CommandOutcome::Exited { code: 0, .. } => GoogleSignInState::Working,
        CommandOutcome::TimedOut => GoogleSignInState::TimedOut,
        CommandOutcome::NotFound => {
            if has_saved_adc_file(env) {
                GoogleSignInState::MissingGcloudWithFile
            } else {
                GoogleSignInState::MissingGcloudNoFile
            }
        }
        CommandOutcome::Exited { stderr, .. } => {
            let lower = stderr.to_ascii_lowercase();
            if lower.contains("invalid_grant")
                || lower.contains("invalid_rapt")
                || lower.contains("reauth")
                || lower.contains("re-auth")
                || lower.contains("expired")
                || lower.contains("revoked")
                || lower.contains("unauthenticated")
            {
                GoogleSignInState::RunOut
            } else if lower.contains("could not automatically determine credentials")
                || lower.contains("no credentials")
                || lower.contains("credentials were not found")
                || lower.contains("application default credentials are not available")
                || lower.contains("did not find")
            {
                GoogleSignInState::NotSaved
            } else {
                GoogleSignInState::OtherError
            }
        }
    }
}

/// Check Google application-default credentials for Vertex model lanes.
pub fn check_google_signin(env: &dyn HostEnv) -> Row {
    check_google_signin_for(env, None)
}

/// Check Google application-default credentials. When `first_model` names the default model of
/// Chat, Work, or `eva` that needs this sign-in and has no API key stand-in, a run-out or unsaved
/// sign-in is a failure instead of a warning. `TimedOut` and `OtherError` always stay warnings.
pub fn check_google_signin_for(env: &dyn HostEnv, first_model: Option<&str>) -> Row {
    let title = "Google sign-in";
    let first = first_model.map(str::trim).filter(|name| !name.is_empty());
    match probe_google_signin(env) {
        GoogleSignInState::Working => Row::ok("google-signin", title, "Working."),
        GoogleSignInState::RunOut if has_env_service_account(env) => {
            let env_ref = if env.os() == Os::Windows { "%GOOGLE_APPLICATION_CREDENTIALS%" } else { "\"$GOOGLE_APPLICATION_CREDENTIALS\"" };
            Row::new(
                "google-signin", title, if first.is_some() { Status::Fail } else { Status::Warn },
                "Google sign-in has run out. A service account file is set in GOOGLE_APPLICATION_CREDENTIALS.",
                format!("To use that service account file, run eva lanes add gemini --service vertex --credentials-file {env_ref}"),
            )
        }
        GoogleSignInState::RunOut => match first {
            Some(name) => Row::new(
                "google-signin",
                title,
                Status::Fail,
                format!("Google sign-in has run out. {name}, the model that answers first, cannot work."),
                GOOGLE_SIGNIN_REAUTH_FIX,
            ),
            None => Row::new(
                "google-signin",
                title,
                Status::Warn,
                "Google sign-in has run out.",
                GOOGLE_SIGNIN_REAUTH_FIX,
            ),
        },
        GoogleSignInState::NotSaved => match first {
            Some(name) => Row::new(
                "google-signin",
                title,
                Status::Fail,
                format!(
                    "No Google sign-in is saved on this computer. {name}, the model that answers first, cannot work."
                ),
                GOOGLE_SIGNIN_FIRST_FIX,
            ),
            None => Row::new(
                "google-signin",
                title,
                Status::Warn,
                "No Google sign-in is saved on this computer.",
                GOOGLE_SIGNIN_FIRST_FIX,
            ),
        },
        GoogleSignInState::MissingGcloudNoFile => Row::new(
            "google-signin",
            title,
            Status::Fail,
            "gcloud is not installed and no saved Google sign-in file was found.",
            GOOGLE_SIGNIN_INSTALL_FIX,
        ),
        GoogleSignInState::MissingGcloudWithFile => Row::new(
            "google-signin",
            title,
            Status::Warn,
            "gcloud is not installed, so the saved Google sign-in file could not be checked.",
            "Install Google's gcloud CLI to verify or refresh your sign-in.",
        ),
        GoogleSignInState::TimedOut => Row::new(
            "google-signin",
            title,
            Status::Warn,
            "Timed out after 10 seconds; could not tell whether Google sign-in is working.",
            "Check your network connection or run: gcloud auth application-default print-access-token",
        ),
        GoogleSignInState::OtherError => Row::new(
            "google-signin",
            title,
            Status::Warn,
            "Could not confirm Google sign-in.",
            GOOGLE_SIGNIN_REAUTH_FIX,
        ),
    }
}

/// Where a model lane obtains its API key or Google service account file.
#[derive(Clone, PartialEq, Eq)]
pub enum LaneKeySource {
    /// Named environment variable (or matching entry in `<data_dir>/secrets.env`).
    EnvVar(String),
    /// Named key stored in the OS credential vault.
    Vault(String),
    /// Path to a one-line Vertex API key file (`api_key_file`).
    KeyFile(String),
    /// Path to a Google Cloud service account JSON file (`credentials_file`).
    CredentialsFile(String),
    /// Non-empty key written directly in configuration (never printed).
    InlinePresent,
}

impl std::fmt::Debug for LaneKeySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EnvVar(v) => f.debug_tuple("EnvVar").field(v).finish(),
            Self::Vault(v) => f.debug_tuple("Vault").field(v).finish(),
            Self::KeyFile(_) => f.write_str("KeyFile(<file>)"),
            Self::CredentialsFile(_) => f.write_str("CredentialsFile(<file>)"),
            Self::InlinePresent => f.write_str("InlinePresent"),
        }
    }
}

const MAX_KEY_FILE_BYTES: usize = 64 * 1024;
const MAX_SA_FILE_BYTES: usize = 1024 * 1024;

fn clean_user_path(raw: &str, home: Option<&Path>) -> Option<PathBuf> {
    let t = raw.trim();
    let c = ['"', '\''].into_iter().find_map(|q| t.strip_prefix(q)?.strip_suffix(q)).map_or(t, str::trim);
    if c.is_empty() || c.bytes().any(|b| matches!(b, 0 | b'\r' | b'\n')) {
        return None;
    }
    if let Some(home) = home {
        if c == "~" { return Some(home.to_path_buf()); }
        if let Some(rest) = c.strip_prefix("~/").or_else(|| c.strip_prefix("~\\")) {
            let mut out = home.to_path_buf();
            out.extend(rest.split(['/', '\\']).filter(|p| !p.is_empty()));
            return Some(out);
        }
    }
    Some(PathBuf::from(c))
}

fn validate_service_account_json(text: &str) -> Result<(), &'static str> {
    let val: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| "is not a Google service account JSON.")?;
    if val.get("type").and_then(serde_json::Value::as_str) != Some("service_account") {
        return Err("is not a Google service account JSON.");
    }
    let valid_uri = |u: &str| {
        matches!(u, "https://oauth2.googleapis.com/token" | "https://accounts.google.com/o/oauth2/token")
    };
    if val.get("token_uri").is_some_and(|u| !u.as_str().is_some_and(valid_uri)) {
        return Err("uses a non-Google token endpoint.");
    }
    Ok(())
}

fn has_env_service_account(env: &dyn HostEnv) -> bool {
    let Some(raw) = env.env_var("GOOGLE_APPLICATION_CREDENTIALS") else { return false };
    let Some(path) = clean_user_path(&raw, env.home_dir().as_deref()) else { return false };
    env.read_file(&path).is_some_and(|t| t.len() <= MAX_SA_FILE_BYTES && validate_service_account_json(&t).is_ok())
}

fn windows_acl_readable_by_others(icacls_output: &str) -> bool {
    const BROAD: &[&str] = &[
        "everyone:", "builtin\\users:", "users:", "nt authority\\authenticated users:",
        "authenticated users:", "builtin\\guests:", "guests:",
        "s-1-1-0:", "s-1-5-11:", "s-1-5-32-545:", "s-1-5-32-546:",
    ];
    icacls_output.lines().any(|line| {
        let low = line.to_ascii_lowercase();
        let Some(rights) = BROAD.iter().find_map(|&pat| {
            low.match_indices(pat).find_map(|(i, _)| {
                (i == 0 || low.as_bytes()[i - 1].is_ascii_whitespace()).then_some(&low[i + pat.len()..])
            })
        }) else {
            return false;
        };
        let (mut deny, mut read) = (false, false);
        for tok in rights.split('(').skip(1).map_while(|g| g.split_once(')').map(|(s, _)| s)).flat_map(|s| s.split(',').map(str::trim)) {
            deny |= matches!(tok, "deny" | "n");
            read |= matches!(tok, "r" | "rx" | "m" | "f" | "gr" | "ga" | "rd");
        }
        !deny && read
    })
}

fn open_file_warning(env: &dyn HostEnv, path: &Path, kind_lower: &str, display: &str) -> Option<String> {
    if env.os() == Os::Windows {
        let target = path.to_string_lossy();
        let (code, text) = env.run(&["icacls", target.as_ref()], Duration::from_secs(5));
        return (code == Some(0) && windows_acl_readable_by_others(&text)).then(|| {
            format!("Other users can read the {kind_lower} for {display} (Windows rights); restrict it in Properties -> Security or with icacls.")
        });
    }
    let mode = env.file_mode(path)? & 0o777;
    (mode & 0o077 != 0).then(|| {
        let what = if mode & 0o044 != 0 { "can read" } else { "have access to" };
        format!("Other users {what} the {kind_lower} for {display} (mode {mode:04o}); run chmod 600 to keep it private.")
    })
}

/// Specification for checking a model lane's API key presence without making a network request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneKeySpec {
    pub lane_id: String,
    pub label: String,
    pub source: LaneKeySource,
}

fn sanitize_row_id_part(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "lane".to_string()
    } else {
        trimmed.to_string()
    }
}

fn secrets_env_has_key(env: &dyn HostEnv, name: &str) -> bool {
    let path = env.data_dir().join(TOKEN_FILE_NAME);
    let Some(contents) = env.read_file(&path) else {
        return false;
    };
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map(str::trim).unwrap_or(line);
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == name {
                let val = v.trim().trim_matches('"').trim_matches('\'').trim();
                if !val.is_empty() {
                    return true;
                }
            }
        }
    }
    false
}

/// Check whether a model lane's required API key is present without ever printing its value.
pub fn check_lane_key(env: &dyn HostEnv, spec: &LaneKeySpec) -> Row {
    let display = if spec.label.trim().is_empty() {
        spec.lane_id.as_str()
    } else {
        spec.label.trim()
    };
    let id = format!("lane-key-{}", sanitize_row_id_part(&spec.lane_id));
    let title = format!("{display} key");

    match &spec.source {
        LaneKeySource::EnvVar(name) => {
            let present = env
                .env_var(name)
                .is_some_and(|v| !v.trim().is_empty())
                || secrets_env_has_key(env, name);
            if present {
                Row::ok(id, title, format!("Key is set in {name}."))
            } else {
                Row::new(
                    id,
                    title,
                    Status::Warn,
                    format!("Key {name} is not set."),
                    format!("Set {name} in your environment or in secrets.env."),
                )
            }
        }
        LaneKeySource::Vault(key) => match env.vault_has_secret(key) {
            Some(true) => Row::ok(
                id,
                title,
                format!("Key \"{key}\" is in the credential vault."),
            ),
            Some(false) => Row::new(
                id,
                title,
                Status::Warn,
                format!("Key \"{key}\" is missing from the credential vault."),
                format!("Save \"{key}\" in the credential vault before using this model lane."),
            ),
            None => Row::new(
                id,
                title,
                Status::Warn,
                format!("Could not check the credential vault for \"{key}\"."),
                "Check that your credential vault is unlocked.",
            ),
        },
        LaneKeySource::KeyFile(raw_path) | LaneKeySource::CredentialsFile(raw_path) => {
            let is_sa = matches!(spec.source, LaneKeySource::CredentialsFile(_));
            let (kind, kind_lower, field, max_bytes) = if is_sa {
                ("Service account file", "service account file", "credentials_file", MAX_SA_FILE_BYTES)
            } else {
                ("API key file", "API key file", "api_key_file", MAX_KEY_FILE_BYTES)
            };
            let sa_fix = "Choose a Google Cloud service account JSON file (with \"type\": \"service_account\").";
            let warn = |detail: String, fix: &str| Row::new(id.clone(), title.clone(), Status::Warn, detail, fix);
            let Some((path, text)) = clean_user_path(raw_path, env.home_dir().as_deref()).and_then(|p| env.read_file(&p).map(|t| (p, t))) else {
                return warn(
                    format!("{kind} for {display} was not found or cannot be read."),
                    &format!("Check the {field} path in eva.toml or update it with /login."),
                );
            };
            if text.len() > max_bytes {
                return warn(format!("{kind} for {display} is too large."), if is_sa { sa_fix } else { "Put only the Vertex API key on one line in the file." });
            }
            if is_sa {
                if let Err(reason) = validate_service_account_json(&text) {
                    return warn(format!("{kind} for {display} {reason}"), sa_fix);
                }
                if env.which("gcloud").is_none() {
                    return warn("gcloud is not installed, so Eva cannot get a token from this service account file.".into(), "Install the Google Cloud CLI, or use a Vertex API key instead.");
                }
            } else {
                let mut lines = text.trim_start_matches('\u{feff}').trim().lines().map(str::trim).filter(|l| !l.is_empty());
                if !matches!((lines.next(), lines.next()), (Some(first), None) if !first.starts_with('{') && first.bytes().all(|b| b.is_ascii_graphic())) {
                    return warn(format!("{kind} for {display} is not a valid one-line API key."), "Put only the Vertex API key on one line, or use credentials_file for a service account JSON.");
                }
            }
            if let Some(msg) = open_file_warning(env, &path, kind_lower, display) {
                return warn(msg, "Restrict the file so only you can read it.");
            }
            Row::ok(id, title, format!("{kind} for {display} is ready."))
        }
        LaneKeySource::InlinePresent => {
            Row::ok(id, title, format!("API key is configured for {display}."))
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct EvaToml {
    #[serde(default)]
    server: Option<EvaServer>,
    #[serde(default)]
    lanes: Vec<EvaLane>,
    #[serde(default)]
    models: Option<EvaLegacyModels>,
    #[serde(default)]
    pub(crate) recordings: Option<EvaRecordings>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct EvaRecordings {
    pub(crate) speech_url: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct EvaServer {
    #[serde(default)]
    bind: String,
}

#[derive(Debug, Deserialize)]
struct EvaLane {
    #[serde(default)]
    id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    kind: String,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    model: String,
}

#[derive(Debug, Default, Deserialize)]
struct EvaLegacyModels {
    #[serde(default)]
    tier2_windows_gpu: Option<EvaLegacyEndpoint>,
    #[serde(default)]
    tier4_fedora_local: Option<EvaLegacyEndpoint>,
}

#[derive(Debug, Deserialize)]
struct EvaLegacyEndpoint {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    label: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    model: String,
}

#[derive(Debug, Clone)]
struct LocalLaneTarget {
    id: String,
    label: String,
    model: String,
    port: u16,
    path_prefix: String,
    display_addr: String,
}

pub(crate) fn parse_loopback_url(url: &str) -> Option<(u16, String, String)> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let (default_port, rest_offset) = if lower.starts_with("http://") {
        (80u16, 7usize)
    } else if lower.starts_with("https://") {
        (443u16, 8usize)
    } else {
        return None;
    };
    let rest = &trimmed[rest_offset..];
    let (authority, path_raw) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    let authority_lower = authority.to_ascii_lowercase();
    let (host, port_str) = if let Some(after_open) = authority_lower.strip_prefix('[') {
        let close = after_open.find(']')?;
        let host = &after_open[..close];
        let after_close = &after_open[close + 1..];
        let port_str = after_close.strip_prefix(':');
        (host, port_str)
    } else {
        match authority_lower.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority_lower.as_str(), None),
        }
    };
    if !matches!(host, "localhost" | "127.0.0.1" | "::1" | "0.0.0.0") {
        return None;
    }
    let port = match port_str {
        Some(p) => p.parse::<u16>().ok().filter(|&v| v > 0)?,
        None => default_port,
    };
    let path_prefix = path_raw.trim_end_matches('/').to_string();
    Some((port, path_prefix, trimmed.to_string()))
}

fn extract_model_names(body: &str) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                let trimmed = id.trim();
                if !trimmed.is_empty() && !names.iter().any(|n| n == trimmed) {
                    names.push(trimmed.to_string());
                }
            }
        }
    }
    if names.is_empty() {
        if let Some(arr) = val.get("models").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(name) = item
                    .get("name")
                    .or_else(|| item.get("id"))
                    .and_then(|v| v.as_str())
                {
                    let trimmed = name.trim();
                    if !trimmed.is_empty() && !names.iter().any(|n| n == trimmed) {
                        names.push(trimmed.to_string());
                    }
                }
            }
        }
    }
    names
}

fn serve_command_for(model: &str, port: u16) -> String {
    let mut cmd = String::from("eva serve");
    let model = model.trim();
    if !model.is_empty() {
        cmd.push(' ');
        cmd.push_str(model);
    }
    if port != DEFAULT_MODEL_PORT {
        cmd.push_str(&format!(" --port {port}"));
    }
    cmd
}

/// Check any local model lane configured in `<EVA_HOME>/eva.toml` that points at this computer.
///
/// Uses only loopback probes (`HostEnv::listening` and `HostEnv::local_text`); returns no rows
/// when no local lane is configured.
pub fn check_local_model(env: &dyn HostEnv) -> Vec<Row> {
    let Some(cfg) = settings_in_use(env) else {
        return Vec::new();
    };

    let mut targets = Vec::new();
    if !cfg.lanes.is_empty() {
        for lane in cfg.lanes {
            if !lane.enabled {
                continue;
            }
            let kind = lane.kind.trim().to_ascii_lowercase();
            if kind != "local" && kind != "openai" {
                continue;
            }
            if let Some((port, path_prefix, display_addr)) = parse_loopback_url(&lane.base_url) {
                targets.push(LocalLaneTarget {
                    id: lane.id,
                    label: lane.label,
                    model: lane.model,
                    port,
                    path_prefix,
                    display_addr,
                });
            }
        }
    } else if let Some(models) = cfg.models {
        for (default_id, ep_opt) in [
            ("tier2_windows_gpu", models.tier2_windows_gpu),
            ("tier4_fedora_local", models.tier4_fedora_local),
        ] {
            if let Some(ep) = ep_opt {
                if !ep.enabled {
                    continue;
                }
                if let Some((port, path_prefix, display_addr)) = parse_loopback_url(&ep.base_url) {
                    targets.push(LocalLaneTarget {
                        id: default_id.to_string(),
                        label: ep.label,
                        model: ep.model,
                        port,
                        path_prefix,
                        display_addr,
                    });
                }
            }
        }
    }

    if targets.is_empty() {
        return Vec::new();
    }

    let single = targets.len() == 1;
    let mut rows = Vec::with_capacity(targets.len());
    for target in targets {
        let display_name = if !target.label.trim().is_empty() {
            target.label.trim().to_string()
        } else if !target.id.trim().is_empty() {
            target.id.trim().to_string()
        } else {
            "local".to_string()
        };
        let row_id = if single {
            "local-model".to_string()
        } else {
            format!("local-model-{}", sanitize_row_id_part(&target.id))
        };
        let title = if single {
            "Local model".to_string()
        } else {
            format!("Local model ({display_name})")
        };
        let cmd = serve_command_for(&target.model, target.port);

        if !env.listening(target.port) {
            rows.push(Row::new(
                row_id,
                title,
                Status::Warn,
                format!(
                    "Local lane {display_name} is not answering at {}.",
                    target.display_addr
                ),
                format!("Start a local model server with: {cmd}"),
            ));
            continue;
        }

        let models_path = if target.path_prefix.is_empty() {
            "/v1/models".to_string()
        } else if target.path_prefix.ends_with("/models") {
            target.path_prefix.clone()
        } else {
            format!("{}/models", target.path_prefix)
        };

        let mut body = env.local_text(target.port, &models_path);
        if body.trim().is_empty() && models_path != "/v1/models" {
            body = env.local_text(target.port, "/v1/models");
        }

        let served = extract_model_names(&body);
        if !served.is_empty() {
            rows.push(Row::ok(
                row_id,
                title,
                format!("Serving {} at {}.", served.join(", "), target.display_addr),
            ));
        } else if !body.trim().is_empty() {
            rows.push(Row::ok(
                row_id,
                title,
                format!("Answering at {} (no models reported).", target.display_addr),
            ));
        } else {
            rows.push(Row::new(
                row_id,
                title,
                Status::Warn,
                format!(
                    "Something is listening at {}, but it did not answer {models_path}.",
                    target.display_addr
                ),
                format!(
                    "Check it with `eva endpoints {}`, or start Eva's server with: {cmd}",
                    target.display_addr
                ),
            ));
        }
    }

    rows
}

const DEFAULT_DAEMON_PORT: u16 = 4310;

/// Plain refusal sentence shared with `eva-d` when no sign-in token is configured.
pub const NO_SIGN_IN_TOKEN_MSG: &str = "No sign-in token is set; run eva setup to make one.";

fn parse_daemon_bind_port(bind: &str) -> Option<u16> {
    let trimmed = bind.trim();
    if trimmed.is_empty() {
        return Some(DEFAULT_DAEMON_PORT);
    }
    let lower = trimmed.to_ascii_lowercase();
    let (host, port_str) = if let Some(after_open) = lower.strip_prefix('[') {
        let close = after_open.find(']')?;
        let host = &after_open[..close];
        let port_str = after_open[close + 1..].strip_prefix(':')?;
        (host, port_str)
    } else {
        lower.rsplit_once(':')?
    };
    if !matches!(host, "127.0.0.1" | "localhost" | "::1" | "0.0.0.0" | "::") {
        return None;
    }
    port_str.parse::<u16>().ok().filter(|&p| p > 0)
}

/// The settings a running `eva-d` uses: `eva.toml`, or the last settings that worked while
/// `eva.toml` is broken.
pub(crate) fn settings_in_use(env: &dyn HostEnv) -> Option<EvaToml> {
    toml::from_str(&env.read_file(&path_in_use(env)?)?).ok()
}

/// Check whether a running `eva-d` daemon has a sign-in token configured.
///
/// Returns no rows when `eva-d` is not listening on its configured loopback port.
pub fn check_sign_in_token(env: &dyn HostEnv) -> Vec<Row> {
    let bind = settings_in_use(env)
        .and_then(|cfg| cfg.server)
        .map(|s| s.bind)
        .unwrap_or_default();
    let Some(port) = parse_daemon_bind_port(&bind) else {
        return Vec::new();
    };
    if !env.listening(port) {
        return Vec::new();
    }
    let body = env.local_text(port, "/api/health");
    if body.trim().is_empty() {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&body) else {
        return Vec::new();
    };
    if val.get("service").and_then(|v| v.as_str()) != Some("eva-d") {
        return Vec::new();
    }

    let title = "Sign-in token";
    let not_set_up = val.get("sign_in").and_then(|v| v.as_str()) == Some("not set up")
        || val.get("bearer_auth_enforced").and_then(|v| v.as_bool()) == Some(false);
    if not_set_up {
        vec![Row::new(
            "sign-in-token",
            title,
            Status::Fail,
            NO_SIGN_IN_TOKEN_MSG,
            "Run `eva setup` to create a sign-in token, then restart eva-d.",
        )]
    } else {
        vec![Row::ok(
            "sign-in-token",
            title,
            format!("Sign-in token is set on the running daemon (port {port})."),
        )]
    }
}

const SETTINGS_TOP_KEYS: &[&str] = &[
    "owner_name",
    "chat_engine",
    "chat_mode",
    "agents",
    "freehand",
    "terminal",
    "server",
    "workbench",
    "telegram",
    "routines",
    "models",
    "lanes",
    "connectors",
    "recordings",
    "approvals",
    "runs",
    "web",
    "chat",
    "chats",
    "harness",
    "live_lookup_words",
    "router",
    "evidence_gate",
];
const SETTINGS_ROUTER_KEYS: &[&str] = &["cli_timeout_grace_secs"];
const SETTINGS_EVIDENCE_GATE_KEYS: &[&str] = &["judges", "timeout_secs", "small_checks"];
const SETTINGS_AGENT_KEYS: &[&str] = &["chat_engine", "workspace", "kits", "plugins"];
const SETTINGS_FREEHAND_KEYS: &[&str] = &[
    "enabled",
    "bin",
    "model",
    "effort",
    "provider",
    "api_base",
    "local_lane",
    "enable_thinking",
    "context_window",
    "switch_on_limit",
];
const SETTINGS_TERMINAL_KEYS: &[&str] = &[
    "enabled",
    "max_sessions",
    "idle_timeout_secs",
    "shell",
    "default_cwd",
    "allowed_cwd_roots",
];
const SETTINGS_CHAT_KEYS: &[&str] = &["approval_wait_secs", "fallback_to_classic"];
const SETTINGS_HARNESS_KEYS: &[&str] = &["command_limit_secs", "max_steps", "tuning"];
const SETTINGS_WEB_KEYS: &[&str] = &[
    "enabled",
    "reader_url",
    "reader_key_env",
    "max_words",
    "timeout_secs",
    "max_response_bytes",
    "max_redirects",
    "allow_hosts",
];
const SETTINGS_SERVER_KEYS: &[&str] = &[
    "bind",
    "cf_access_allowed_emails",
    "work_access",
    "chat_access",
    "browser_access",
    "new_app_full_access",
    "fast_single_source",
    "local_socket",
    "public_url",
];
const SETTINGS_WORKBENCH_KEYS: &[&str] = &[
    "wb_bin",
    "watcher_id",
    "poll_interval_secs",
    "stall_secs",
    "default_repo",
    "scratch_repo",
    "run_folders",
    "run_policy",
    "default_profile",
];
const SETTINGS_TELEGRAM_KEYS: &[&str] = &[
    "enabled",
    "bot_username",
    "allowed_user_ids",
    "owner_chat_id",
    "api_base",
    "quiet_hours_start_utc",
    "quiet_hours_end_utc",
];
const SETTINGS_ROUTINES_KEYS: &[&str] = &[
    "morning_brief_enabled",
    "morning_brief_hour_utc",
    "adc_health_monitor_enabled",
    "adc_check_interval_mins",
    "morning_brief_minute_utc",
    "late_run_window_mins",
    "morning_brief_timeout_secs",
    "custom_enabled",
    "run_timeout_secs",
    "retry_after_secs",
    "max_steps",
    "max_custom",
    "keep_runs",
    "notifications",
];
const SETTINGS_MODELS_KEYS: &[&str] = &[
    "tier1_vertex_adc",
    "tier2_windows_gpu",
    "tier3_codex_wrapper",
    "tier4_amazon_ergo",
    "tier4_fedora_local",
];
const SETTINGS_VERTEX_TIER_KEYS: &[&str] = &[
    "enabled",
    "label",
    "project_id",
    "location",
    "model",
    "fast_model",
    "thinking_headroom_tokens",
    "thinking_level",
    "timeout_secs",
];
const SETTINGS_ENDPOINT_TIER_KEYS: &[&str] =
    &["enabled", "label", "base_url", "model", "timeout_secs"];
const SETTINGS_CODEX_TIER_KEYS: &[&str] = &[
    "enabled",
    "omp_bin",
    "omp_preset",
    "codex_bin",
    "timeout_secs",
];
const SETTINGS_LANE_KEYS: &[&str] = &[
    "id",
    "label",
    "kind",
    "enabled",
    "purposes",
    "read_only",
    "timeout_secs",
    "max_output_tokens",
    "thinking_headroom_tokens",
    "thinking_level",
    "project_id",
    "location",
    "model",
    "fast_model",
    "base_url",
    "api_key",
    "api_key_env",
    "api_key_vault",
    "api_key_file",
    "credentials_file",
    "bin",
    "args",
    "preset",
    "probe_bin",
];
const SETTINGS_CONNECTORS_KEYS: &[&str] = &[
    "skills_dirs",
    "accounts",
    "probe_enabled",
    "probe_interval_secs",
    "probe_timeout_secs",
    "slack_channels",
];
const SETTINGS_ACCOUNT_KEYS: &[&str] = &[
    "id",
    "label",
    "scope",
    "email",
    "imap_host",
    "imap_port",
    "calendar_ics_url",
    "password_env_key",
    "enabled",
];
/// All but the two of the speech server belonged to Recordings, which left Eva. An eva.toml that
/// still has them is fine.
const SETTINGS_RECORDINGS_KEYS: &[&str] = &[
    "enabled",
    "speech_url",
    "storage_dir",
    "auto_analyse",
    "auto_propose",
    "max_upload_mb",
    "retention_days",
    "speech_timeout_secs",
    "launch_dedupe_secs",
    "workbench_profile",
    "workbench_assistant",
    "templates_dir",
];
const SETTINGS_APPROVALS_KEYS: &[&str] = &["command_timeout_secs"];
const SETTINGS_RUNS_KEYS: &[&str] = &["workspace_roots", "private_folders"];

fn settings_line_col(txt: &str, byte_offset: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut col = 1usize;
    let target = byte_offset.min(txt.len());
    for (idx, ch) in txt.char_indices() {
        if idx >= target {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

pub(crate) fn format_settings_parse_error(path: &Path, txt: &str, err: &toml::de::Error) -> String {
    let (line, col) = err
        .span()
        .map(|s| settings_line_col(txt, s.start))
        .unwrap_or((1, 1));
    let reason = err
        .message()
        .replace(['\r', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let reason = hide_values(reason.trim_end_matches('.'));
    format!(
        "Settings file {} could not be read at line {line}, column {col}: {reason}.",
        path.display()
    )
}

fn settings_levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    if a_chars.is_empty() {
        return b_chars.len();
    }
    if b_chars.is_empty() {
        return a_chars.len();
    }
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

fn settings_nearest_key(unknown: &str, known: &[&'static str]) -> Option<&'static str> {
    let mut best: Option<(usize, &'static str)> = None;
    for &cand in known {
        let dist = settings_levenshtein(unknown, cand);
        let max_len = unknown.len().max(cand.len());
        if dist <= 3 && dist * 2 <= max_len {
            match best {
                None => best = Some((dist, cand)),
                Some((best_dist, best_cand))
                    if dist < best_dist || (dist == best_dist && cand < best_cand) =>
                {
                    best = Some((dist, cand));
                }
                _ => {}
            }
        }
    }
    best.map(|(_, s)| s)
}

fn collect_unknown_table_keys(
    table: &toml::map::Map<String, toml::Value>,
    prefix: &str,
    known: &[&'static str],
    out: &mut Vec<String>,
) {
    for key in table.keys() {
        if !known.contains(&key.as_str()) {
            let full = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            match settings_nearest_key(key, known) {
                Some(near) => out.push(format!("{full} (nearest: {near})")),
                None => out.push(full),
            }
        }
    }
}

fn collect_settings_unknown_keys(raw: &toml::Value) -> Vec<String> {
    let mut out = Vec::new();
    let Some(root) = raw.as_table() else {
        return out;
    };
    collect_unknown_table_keys(root, "", SETTINGS_TOP_KEYS, &mut out);
    if let Some(t) = root.get("agents").and_then(toml::Value::as_table) {
        for (agent_id, val) in t {
            if let Some(sub) = val.as_table() {
                collect_unknown_table_keys(sub, &format!("agents.{agent_id}"), SETTINGS_AGENT_KEYS, &mut out);
            }
        }
    }
    if let Some(t) = root.get("freehand").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "freehand", SETTINGS_FREEHAND_KEYS, &mut out);
    }
    if let Some(t) = root.get("terminal").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "terminal", SETTINGS_TERMINAL_KEYS, &mut out);
    }
    if let Some(t) = root.get("chat").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "chat", SETTINGS_CHAT_KEYS, &mut out);
    }
    if let Some(t) = root.get("chats").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "chats", &["put_away_after"], &mut out);
    }
    if let Some(t) = root.get("harness").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "harness", SETTINGS_HARNESS_KEYS, &mut out);
    }
    if let Some(t) = root.get("web").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "web", SETTINGS_WEB_KEYS, &mut out);
    }
    if let Some(t) = root.get("router").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "router", SETTINGS_ROUTER_KEYS, &mut out);
    }
    if let Some(t) = root.get("evidence_gate").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "evidence_gate", SETTINGS_EVIDENCE_GATE_KEYS, &mut out);
    }
    if let Some(t) = root.get("server").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "server", SETTINGS_SERVER_KEYS, &mut out);
    }
    if let Some(t) = root.get("workbench").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "workbench", SETTINGS_WORKBENCH_KEYS, &mut out);
    }
    if let Some(t) = root.get("telegram").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "telegram", SETTINGS_TELEGRAM_KEYS, &mut out);
    }
    if let Some(t) = root.get("routines").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "routines", SETTINGS_ROUTINES_KEYS, &mut out);
    }
    if let Some(t) = root.get("models").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "models", SETTINGS_MODELS_KEYS, &mut out);
        if let Some(sub) = t.get("tier1_vertex_adc").and_then(toml::Value::as_table) {
            collect_unknown_table_keys(sub, "models.tier1_vertex_adc", SETTINGS_VERTEX_TIER_KEYS, &mut out);
        }
        if let Some(sub) = t.get("tier2_windows_gpu").and_then(toml::Value::as_table) {
            collect_unknown_table_keys(sub, "models.tier2_windows_gpu", SETTINGS_ENDPOINT_TIER_KEYS, &mut out);
        }
        if let Some(sub) = t.get("tier3_codex_wrapper").and_then(toml::Value::as_table) {
            collect_unknown_table_keys(sub, "models.tier3_codex_wrapper", SETTINGS_CODEX_TIER_KEYS, &mut out);
        }
        if let Some(sub) = t.get("tier4_amazon_ergo").and_then(toml::Value::as_table) {
            collect_unknown_table_keys(sub, "models.tier4_amazon_ergo", SETTINGS_CODEX_TIER_KEYS, &mut out);
        }
        if let Some(sub) = t.get("tier4_fedora_local").and_then(toml::Value::as_table) {
            collect_unknown_table_keys(sub, "models.tier4_fedora_local", SETTINGS_ENDPOINT_TIER_KEYS, &mut out);
        }
    }
    if let Some(arr) = root.get("lanes").and_then(toml::Value::as_array) {
        for (idx, item) in arr.iter().enumerate() {
            if let Some(sub) = item.as_table() {
                collect_unknown_table_keys(sub, &format!("lanes[{idx}]"), SETTINGS_LANE_KEYS, &mut out);
            }
        }
    }
    if let Some(t) = root.get("connectors").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "connectors", SETTINGS_CONNECTORS_KEYS, &mut out);
        if let Some(arr) = t.get("accounts").and_then(toml::Value::as_array) {
            for (idx, item) in arr.iter().enumerate() {
                if let Some(sub) = item.as_table() {
                    collect_unknown_table_keys(
                        sub,
                        &format!("connectors.accounts[{idx}]"),
                        SETTINGS_ACCOUNT_KEYS,
                        &mut out,
                    );
                }
            }
        }
    }
    if let Some(t) = root.get("recordings").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "recordings", SETTINGS_RECORDINGS_KEYS, &mut out);
    }
    if let Some(t) = root.get("approvals").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "approvals", SETTINGS_APPROVALS_KEYS, &mut out);
    }
    if let Some(t) = root.get("runs").and_then(toml::Value::as_table) {
        collect_unknown_table_keys(t, "runs", SETTINGS_RUNS_KEYS, &mut out);
    }
    out
}

fn non_empty_str(tbl: &toml::map::Map<String, toml::Value>, key: &str) -> bool {
    tbl.get(key)
        .and_then(toml::Value::as_str)
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

fn collect_unintentionally_off_lanes(raw: &toml::Value) -> Vec<String> {
    let mut out = Vec::new();
    let Some(root) = raw.as_table() else {
        return out;
    };

    if let Some(arr) = root.get("lanes").and_then(toml::Value::as_array) {
        if !arr.is_empty() {
            for (idx, item) in arr.iter().enumerate() {
                let Some(tbl) = item.as_table() else {
                    continue;
                };
                if tbl.get("enabled").and_then(toml::Value::as_bool) == Some(false) {
                    continue;
                }
                let id = tbl
                    .get("id")
                    .and_then(toml::Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| format!("lanes[{idx}]"));
                let kind = tbl
                    .get("kind")
                    .and_then(toml::Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                match kind.as_str() {
                    "vertex" => {
                        let key = ["api_key", "api_key_env", "api_key_vault", "api_key_file", "credentials_file"]
                            .iter()
                            .any(|name| non_empty_str(tbl, name));
                        if !key && !non_empty_str(tbl, "project_id") {
                            out.push(format!("{id} (no project id)"));
                        }
                    }
                    "openai" => {
                        if !non_empty_str(tbl, "base_url") {
                            out.push(format!("{id} (no address)"));
                        }
                    }
                    "codex" | "cli" => {}
                    _ => out.push(format!("{id} (unknown lane kind)")),
                }
            }
            return out;
        }
    }

    if let Some(models) = root.get("models").and_then(toml::Value::as_table) {
        // tier1_vertex_adc
        match models.get("tier1_vertex_adc").and_then(toml::Value::as_table) {
            None => out.push("tier1_vertex_adc (section missing in the settings file)".to_string()),
            Some(tbl) if tbl.get("enabled").and_then(toml::Value::as_bool) == Some(false) => {}
            Some(tbl) if !non_empty_str(tbl, "project_id") => {
                out.push("tier1_vertex_adc (no project id)".to_string());
            }
            Some(_) => {}
        }
        // tier2_windows_gpu
        match models.get("tier2_windows_gpu").and_then(toml::Value::as_table) {
            None => out.push("tier2_windows_gpu (section missing in the settings file)".to_string()),
            Some(tbl) if tbl.get("enabled").and_then(toml::Value::as_bool) == Some(false) => {}
            Some(tbl) if tbl.get("enabled").and_then(toml::Value::as_bool) != Some(true) => {
                out.push("tier2_windows_gpu (switched off by default; enabled = true is not set)".to_string());
            }
            Some(tbl) if !non_empty_str(tbl, "base_url") => {
                out.push("tier2_windows_gpu (no address)".to_string());
            }
            Some(_) => {}
        }
        // tier3_codex_wrapper
        match models.get("tier3_codex_wrapper").and_then(toml::Value::as_table) {
            None => out.push("tier3_codex_wrapper (section missing in the settings file)".to_string()),
            Some(tbl) if tbl.get("enabled").and_then(toml::Value::as_bool) == Some(false) => {}
            Some(tbl) => {
                if let Some(bin) = tbl.get("omp_bin").and_then(toml::Value::as_str) {
                    if bin.trim().is_empty() {
                        out.push("tier3_codex_wrapper (no address)".to_string());
                    }
                }
            }
        }
        // tier4_amazon_ergo
        match models.get("tier4_amazon_ergo").and_then(toml::Value::as_table) {
            None => out.push("tier4_amazon_ergo (section missing in the settings file)".to_string()),
            Some(tbl) if tbl.get("enabled").and_then(toml::Value::as_bool) == Some(false) => {}
            Some(tbl) => {
                if let Some(bin) = tbl.get("omp_bin").and_then(toml::Value::as_str) {
                    if bin.trim().is_empty() {
                        out.push("tier4_amazon_ergo (no address)".to_string());
                    }
                }
            }
        }
        // tier4_fedora_local
        match models.get("tier4_fedora_local").and_then(toml::Value::as_table) {
            None => out.push("tier4_fedora_local (section missing in the settings file)".to_string()),
            Some(tbl) if tbl.get("enabled").and_then(toml::Value::as_bool) == Some(false) => {}
            Some(tbl) if tbl.get("enabled").and_then(toml::Value::as_bool) != Some(true) => {
                out.push("tier4_fedora_local (switched off by default; enabled = true is not set)".to_string());
            }
            Some(tbl) if !non_empty_str(tbl, "base_url") => {
                out.push("tier4_fedora_local (no address)".to_string());
            }
            Some(_) => {}
        }
    }

    out
}

/// Check whether `eva-d` can use `<data_dir>/eva.toml`, and look for unknown keys and lanes that
/// are off without being switched off.
pub fn check_settings_file(env: &dyn HostEnv) -> Row {
    let title = "Settings file";
    let data_dir = env.data_dir();
    let path = data_dir.join(SETTINGS_FILE);
    match problem_with(env, &path) {
        None => {}
        Some(SettingsProblem::NoPermission { .. }) => {
            return Row::new(
                "settings-file",
                title,
                Status::Fail,
                format!("Settings file {} could not be read. Your account has no permission to open it.", path.display()),
                "Run `eva doctor settings-file --fix` to let your account read it again.",
            );
        }
        Some(SettingsProblem::Unusable(reason)) => {
            let fix = if env.is_file(&last_good_path(&data_dir)) {
                "Run `eva doctor settings-file --fix` to put back the last settings that worked, or correct the file by hand."
            } else {
                "Fix the mistake in eva.toml and run `eva doctor` again."
            };
            return Row::new("settings-file", title, Status::Fail, reason, fix);
        }
    }
    let Some(raw) = env
        .read_raw_file(&path)
        .and_then(|txt| toml::from_str::<toml::Value>(&txt).ok())
    else {
        return Row::ok(
            "settings-file",
            title,
            "No settings file found; using defaults.",
        );
    };

    let unknown = collect_settings_unknown_keys(&raw);
    let off_lanes = collect_unintentionally_off_lanes(&raw);
    if !unknown.is_empty() || !off_lanes.is_empty() {
        let mut parts = Vec::new();
        if !unknown.is_empty() {
            parts.push(format!("Unknown keys: {}", unknown.join(", ")));
        }
        if !off_lanes.is_empty() {
            parts.push(format!(
                "Lanes off without being switched off: {}",
                off_lanes.join(", ")
            ));
        }
        return Row::new(
            "settings-file",
            title,
            Status::Warn,
            format!("{}.", parts.join("; ")),
            "Review eva.toml to fix unknown keys or configure/switch off unused lanes.",
        );
    }

    Row::ok(
        "settings-file",
        title,
        format!("{} parsed with no unknown keys.", path.display()),
    )
}

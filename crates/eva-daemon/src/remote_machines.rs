//! Safe, read-only SSH bridge for discovering Code Factories and Workbench runs on paired
//! remote machines managed by `eva-machines`.
//!
//! Security invariants:
//! - Target hosts are resolved strictly from saved `eva_machines::Machines` entries by label;
//!   arbitrary SSH hostnames from HTTP query parameters or CLI flags are never accepted.
//! - SSH runs non-interactively with `-o BatchMode=yes -o ConnectTimeout=5 -o StrictHostKeyChecking=yes`.
//! - Remote probes are fixed compile-time constants with zero user-controlled shell interpolation.
//! - Offline or unreachable remotes return structured `RemoteWarning` items rather than HTTP 500.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use eva_factory::{FactoryLevel, FactoryRecipe};
use eva_machines::{MachineSummary, Machines, SystemHost, PQ_KEX_OPTION};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Maximum wall-clock duration for a single read-only SSH probe.
const SSH_PROBE_TIMEOUT: Duration = Duration::from_secs(12);

/// Fixed, read-only POSIX shell probe listing saved recipes and discovered legacy factories.
const REMOTE_FACTORIES_PROBE: &str = r#"sh -c '
for base in "$HOME/.eva/factories" "$HOME/.eva-runtime/factories"; do
  [ -d "$base" ] || continue
  for d in "$base"/*; do
    [ -d "$d" ] || continue
    for f in "$d/factory.toml" "$d/recipe.toml"; do
      if [ -f "$f" ]; then
        printf "===EVA_RECIPE===%s\n" "$f"
        cat "$f"
        printf "\n===EVA_END===\n"
        break
      fi
    done
  done
done
for d in "$HOME"/*-factory; do
  [ -d "$d" ] || continue
  printf "===EVA_DISCOVERED===%s\n" "$d"
  if [ -f "$d/factory.yaml" ]; then
    cat "$d/factory.yaml"
  elif [ -f "$d/factory.yml" ]; then
    cat "$d/factory.yml"
  fi
  printf "\n===EVA_END===\n"
done
for f in "$HOME"/*/factory.yaml "$HOME"/*/factory.yml "$HOME"/*/.workspace/*factory*/factory.yaml "$HOME"/*/.workspace/*factory*/factory.yml; do
  [ -f "$f" ] || continue
  d=$(dirname "$f")
  printf "===EVA_DISCOVERED===%s\n" "$d"
  cat "$f"
  printf "\n===EVA_END===\n"
done
'"#;

/// Fixed, read-only POSIX shell probe listing remote `wb` runs as JSON.
const REMOTE_RUNS_PROBE: &str = r#"sh -c '
wb_bin=""
for cand in "$HOME/.cargo/bin/wb" "$HOME/.local/bin/wb"; do
  if [ -x "$cand" ]; then
    wb_bin="$cand"
    break
  fi
done
if [ -z "$wb_bin" ]; then
  wb_bin=$(command -v wb 2>/dev/null || true)
fi
if [ -z "$wb_bin" ]; then
  echo "wb binary not found on remote machine" >&2
  exit 127
fi
"$wb_bin" list --json 2>/dev/null || "$wb_bin" status --json
'"#;

/// Neutral metadata for a factory discovered or saved on a paired remote machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteFactoryItem {
    pub name: String,
    pub folder: String,
    pub level: FactoryLevel,
    /// Either `"recipe"` (saved in remote Eva) or `"discovered"` (legacy folder/yaml).
    pub source: String,
    pub machine: String,
    pub checks: Vec<String>,
    #[serde(default = "default_auto_worker")]
    pub worker: String,
    #[serde(default)]
    pub checks_proven: bool,
}

fn default_auto_worker() -> String {
    "auto".to_string()
}

/// Non-fatal warning when a paired remote machine is offline or unreachable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteWarning {
    pub machine: String,
    pub error: String,
}

/// Parsed `?machine=` selection validated strictly against saved machines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineSelection {
    Local,
    All,
    Named(String),
}

impl MachineSelection {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Local => "local",
            Self::All => "all",
            Self::Named(name) => name.as_str(),
        }
    }
}

/// Resolve `?machine=` strictly against saved machine labels (`local`, `all`, or a saved label).
pub fn parse_machine_selection(
    raw: Option<&str>,
    saved: &[MachineSummary],
) -> Result<MachineSelection, String> {
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("local") {
        return Ok(MachineSelection::Local);
    }
    if trimmed.eq_ignore_ascii_case("all") {
        return Ok(MachineSelection::All);
    }
    if let Some(found) = saved
        .iter()
        .find(|m| m.label.eq_ignore_ascii_case(trimmed))
    {
        return Ok(MachineSelection::Named(found.label.clone()));
    }
    Err(format!(
        "Unknown machine '{trimmed}'; pair it first or choose 'local' or 'all'."
    ))
}

/// Injectable remote-machine bridge for testability across all operating systems.
pub trait RemoteMachineClient: Send + Sync {
    fn list_saved_machines(&self, eva_home: &Path) -> Vec<MachineSummary>;
    fn list_remote_factories(
        &self,
        machine: &MachineSummary,
    ) -> Result<Vec<RemoteFactoryItem>, String>;
    fn list_remote_runs(&self, machine: &MachineSummary) -> Result<Vec<Value>, String>;
}

/// Production implementation backed by `eva_machines::Machines` and OpenSSH.
#[derive(Debug, Default, Clone, Copy)]
pub struct SshRemoteMachineClient;

impl RemoteMachineClient for SshRemoteMachineClient {
    fn list_saved_machines(&self, eva_home: &Path) -> Vec<MachineSummary> {
        Machines::new(eva_home, SystemHost::new()).list()
    }

    fn list_remote_factories(
        &self,
        machine: &MachineSummary,
    ) -> Result<Vec<RemoteFactoryItem>, String> {
        let stdout = run_ssh_probe(machine, REMOTE_FACTORIES_PROBE)?;
        Ok(parse_remote_factories_output(&stdout, &machine.label))
    }

    fn list_remote_runs(&self, machine: &MachineSummary) -> Result<Vec<Value>, String> {
        let stdout = run_ssh_probe(machine, REMOTE_RUNS_PROBE)?;
        parse_remote_runs_output(&stdout, &machine.label)
    }
}

fn run_ssh_probe(machine: &MachineSummary, remote_cmd: &'static str) -> Result<String, String> {
    eva_machines::identity::target(&machine.target)
        .map_err(|e| format!("Invalid saved SSH target for '{}': {e}", machine.label))?;

    let mut cmd = Command::new("ssh");
    cmd.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=5",
        "-o",
        "StrictHostKeyChecking=yes",
    ]);
    if machine.require_pq_kex {
        cmd.args(["-o", PQ_KEX_OPTION]);
    }
    if let Some(port) = machine.port {
        cmd.args(["-p", &port.to_string()]);
    }
    cmd.args(["--", &machine.target, remote_cmd]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start ssh for '{}': {e}", machine.label))?;

    // Drain stdout and stderr concurrently on helper threads so large remote payloads
    // (such as `wb list --json` with dozens of runs) cannot fill the OS pipe buffer and deadlock.
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stdout_pipe {
            let _ = pipe.take(16 * 1024 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr_pipe {
            let _ = pipe.take(256 * 1024).read_to_end(&mut buf);
        }
        buf
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if start.elapsed() >= SSH_PROBE_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(format!(
                        "Timed out reaching '{}' over SSH.",
                        machine.label
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(format!("SSH probe failed for '{}': {e}", machine.label));
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
        let detail = if stderr.is_empty() {
            format!("ssh exited with status {}", status)
        } else {
            stderr.lines().next().unwrap_or(&stderr).to_string()
        };
        return Err(format!("Could not reach '{}': {detail}", machine.label));
    }
    Ok(String::from_utf8_lossy(&stdout_bytes).into_owned())
}

/// Parse the delimited output of `REMOTE_FACTORIES_PROBE` into deduplicated `RemoteFactoryItem`s.
pub(crate) fn parse_remote_factories_output(raw: &str, machine_label: &str) -> Vec<RemoteFactoryItem> {
    let mut items = Vec::new();
    let mut seen_folders: HashSet<String> = HashSet::new();
    let mut seen_recipe_names: HashSet<String> = HashSet::new();

    let mut mode: Option<&'static str> = None;
    let mut header_path = String::new();
    let mut body = String::new();

    for line in raw.lines() {
        if let Some(path) = line.strip_prefix("===EVA_RECIPE===") {
            mode = Some("recipe");
            header_path = path.trim().to_string();
            body.clear();
            continue;
        }
        if let Some(path) = line.strip_prefix("===EVA_DISCOVERED===") {
            mode = Some("discovered");
            header_path = path.trim().to_string();
            body.clear();
            continue;
        }
        if line == "===EVA_END===" {
            match mode.take() {
                Some("recipe") => {
                    if let Some(item) = parse_recipe_block(&header_path, &body, machine_label) {
                        if seen_recipe_names.insert(item.name.clone()) {
                            seen_folders.insert(item.folder.clone());
                            items.push(item);
                        }
                    }
                }
                Some("discovered") => {
                    if !header_path.is_empty() && seen_folders.insert(header_path.clone()) {
                        let item = parse_discovered_block(&header_path, &body, machine_label);
                        items.push(item);
                    }
                }
                _ => {}
            }
            header_path.clear();
            body.clear();
            continue;
        }
        if mode.is_some() {
            body.push_str(line);
            body.push('\n');
        }
    }

    items
}

fn parse_recipe_block(
    recipe_path: &str,
    body: &str,
    machine_label: &str,
) -> Option<RemoteFactoryItem> {
    if let Ok(recipe) = FactoryRecipe::from_toml_str(body) {
        return Some(RemoteFactoryItem {
            name: recipe.name,
            folder: recipe.folder,
            level: recipe.level,
            source: "recipe".to_string(),
            machine: machine_label.to_string(),
            checks: recipe.checks,
            worker: recipe.worker,
            checks_proven: true,
        });
    }
    let val = toml::from_str::<toml::Value>(body).ok()?;
    let fallback_name = Path::new(recipe_path)
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("factory")
        .to_string();
    let name = val
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(fallback_name);
    let folder = val
        .get("folder")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let level = val
        .get("level")
        .and_then(|v| v.as_str())
        .and_then(|s| FactoryLevel::parse(s).ok())
        .unwrap_or(FactoryLevel::Guarded);
    let worker = val
        .get("worker")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("auto")
        .to_string();
    let checks = val
        .get("checks")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    Some(RemoteFactoryItem {
        name,
        folder,
        level,
        source: "recipe".to_string(),
        machine: machine_label.to_string(),
        checks,
        worker,
        checks_proven: false,
    })
}

fn parse_discovered_block(folder: &str, body: &str, machine_label: &str) -> RemoteFactoryItem {
    let mut name = None;
    let mut checks = Vec::new();
    let mut in_checks = false;

    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if in_checks {
            if let Some(rest) = trimmed.strip_prefix('-') {
                let item = rest
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'')
                    .trim()
                    .to_string();
                if !item.is_empty() {
                    checks.push(item);
                }
                continue;
            }
            in_checks = false;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key == "name" && name.is_none() {
                let cleaned = val.trim_matches('"').trim_matches('\'').trim();
                if !cleaned.is_empty() {
                    name = Some(cleaned.to_string());
                }
            } else if key == "checks" || key == "commands" {
                if val.is_empty() {
                    in_checks = true;
                } else if val.starts_with('[') && val.ends_with(']') {
                    for part in val[1..val.len() - 1].split(',') {
                        let cleaned = part.trim().trim_matches('"').trim_matches('\'').trim();
                        if !cleaned.is_empty() {
                            checks.push(cleaned.to_string());
                        }
                    }
                } else {
                    let cleaned = val.trim_matches('"').trim_matches('\'').trim();
                    if !cleaned.is_empty() {
                        checks.push(cleaned.to_string());
                    }
                }
            }
        }
    }

    let derived_name = name.unwrap_or_else(|| {
        Path::new(folder)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("factory")
            .to_string()
    });

    RemoteFactoryItem {
        name: derived_name,
        folder: folder.to_string(),
        level: FactoryLevel::Guarded,
        source: "discovered".to_string(),
        machine: machine_label.to_string(),
        checks,
        worker: "auto".to_string(),
        checks_proven: false,
    }
}

/// Parse remote `wb list --json` (or `wb status --json`) stdout into standard run summary objects
/// tagged with `"machine": machine_label`.
pub(crate) fn parse_remote_runs_output(
    raw: &str,
    machine_label: &str,
) -> Result<Vec<Value>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|e| format!("Invalid JSON from remote wb on '{machine_label}': {e}"))?;

    let rows: Vec<Value> = if let Some(arr) = parsed.as_array() {
        arr.clone()
    } else if let Some(arr) = parsed.get("instances").and_then(|v| v.as_array()) {
        arr.clone()
    } else if let Some(arr) = parsed.get("runs").and_then(|v| v.as_array()) {
        arr.clone()
    } else {
        Vec::new()
    };

    let now = crate::runs::now_epoch();
    let mut out = Vec::with_capacity(rows.len());
    for inst in rows {
        out.push(map_remote_run_row(&inst, machine_label, now));
    }
    Ok(out)
}

fn map_remote_run_row(inst: &Value, machine_label: &str, now: f64) -> Value {
    let id = inst
        .get("instance_id")
        .or_else(|| inst.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let status = inst.get("status").and_then(|v| v.as_str()).unwrap_or("");
    let (state, state_label) = crate::runs::state_of(status);
    let cp = crate::runs::checkpoint(inst);
    let task = crate::runs::full_task(inst, &cp);
    let title = if let Some(explicit) = inst
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        explicit.to_string()
    } else {
        crate::runs::title_of(&task)
    };
    let workflow = inst
        .get("workflow")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| crate::runs::workflow_of(&cp));

    let started = parse_ts(inst.get("started_at"));
    let updated = parse_ts(inst.get("updated_at"));
    let finished = parse_ts(inst.get("finished_at")).or_else(|| {
        if matches!(state, "done" | "failed" | "stopped") {
            updated
        } else {
            None
        }
    });
    let elapsed = started.map(|s| (finished.unwrap_or(now) - s).max(0.0).round() as u64);

    json!({
        "id": id,
        "title": title,
        "kind": "run",
        "workflow": workflow,
        "repo": inst.get("repo").cloned().unwrap_or(Value::Null),
        "profile": inst.get("profile_id").or_else(|| inst.get("profile")).cloned().unwrap_or(Value::Null),
        "harness": inst.get("harness").cloned().unwrap_or(Value::Null),
        "autonomy": inst.get("autonomy").cloned().unwrap_or(Value::Null),
        "status": status,
        "state": state,
        "state_label": state_label,
        "progress_pct": inst.get("progress_pct").cloned().unwrap_or(Value::Null),
        "started_at": format_ts_json(inst.get("started_at"), started),
        "updated_at": format_ts_json(inst.get("updated_at"), updated),
        "finished_at": format_ts_json(inst.get("finished_at"), finished),
        "elapsed_s": elapsed,
        "cost_usd": inst.get("cost_usd").cloned().unwrap_or(Value::Null),
        "tokens": {
            "prompt": inst.get("prompt_tokens").cloned().unwrap_or(Value::Null),
            "completion": inst.get("completion_tokens").cloned().unwrap_or(Value::Null),
        },
        "machine": machine_label,
    })
}

fn parse_ts(val: Option<&Value>) -> Option<f64> {
    let v = val?;
    if let Some(n) = v.as_f64() {
        return Some(n);
    }
    if let Some(s) = v.as_str() {
        if let Ok(n) = s.trim().parse::<f64>() {
            return Some(n);
        }
        return crate::runs::parse_iso(s);
    }
    None
}

fn format_ts_json(raw: Option<&Value>, epoch: Option<f64>) -> Value {
    if let Some(s) = raw.and_then(|v| v.as_str()) {
        if s.contains('T') && s.ends_with('Z') {
            return json!(s);
        }
    }
    epoch
        .filter(|e| *e > 0.0)
        .map(|e| json!(crate::runs::iso(e)))
        .unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_machine(label: &str) -> MachineSummary {
        MachineSummary {
            label: label.to_string(),
            target: "user@192.0.2.10".to_string(),
            port: None,
            os: None,
            require_pq_kex: false,
            checked: None,
            last_check: None,
        }
    }

    #[test]
    fn parse_machine_selection_strictly_validates_saved_labels() {
        let saved = vec![sample_machine("fedora"), sample_machine("workstation")];
        assert_eq!(
            parse_machine_selection(None, &saved).unwrap(),
            MachineSelection::Local
        );
        assert_eq!(
            parse_machine_selection(Some("local"), &saved).unwrap(),
            MachineSelection::Local
        );
        assert_eq!(
            parse_machine_selection(Some("all"), &saved).unwrap(),
            MachineSelection::All
        );
        assert_eq!(
            parse_machine_selection(Some("FEDORA"), &saved).unwrap(),
            MachineSelection::Named("fedora".to_string())
        );
        assert!(parse_machine_selection(Some("user@192.0.2.99"), &saved).is_err());
        assert!(parse_machine_selection(Some("unknown"), &saved).is_err());
    }

    #[test]
    fn parse_remote_factories_output_parses_recipes_and_discovered() {
        let raw = r#"===EVA_RECIPE===/home/user/.eva/factories/demo-api/factory.toml
version = 1
name = "demo-api"
folder = "/home/user/demo-api"
checks = ["cargo test"]
worker = "auto"
level = "assisted"
repair_passes = 3
===EVA_END===
===EVA_DISCOVERED===/home/user/legacy-factory
name: legacy-web
checks:
  - npm test
===EVA_END===
"#;
        let items = parse_remote_factories_output(raw, "fedora");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "demo-api");
        assert_eq!(items[0].source, "recipe");
        assert_eq!(items[0].level, FactoryLevel::Assisted);
        assert_eq!(items[0].machine, "fedora");
        assert_eq!(items[0].checks, vec!["cargo test"]);

        assert_eq!(items[1].name, "legacy-web");
        assert_eq!(items[1].source, "discovered");
        assert_eq!(items[1].level, FactoryLevel::Guarded);
        assert_eq!(items[1].machine, "fedora");
        assert_eq!(items[1].checks, vec!["npm test"]);
    }

    #[test]
    fn parse_remote_runs_output_maps_instances_and_tags_machine() {
        let raw = r#"{
            "instances": [
                {
                    "instance_id": "run-20261204-120000-abcd",
                    "status": "running",
                    "repo": "demo-repo",
                    "task": "Fix widget parser",
                    "started_at": 1796385600,
                    "updated_at": 1796385660,
                    "progress_pct": 45
                }
            ]
        }"#;
        let runs = parse_remote_runs_output(raw, "fedora").unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0]["id"], "run-20261204-120000-abcd");
        assert_eq!(runs[0]["state"], "running");
        assert_eq!(runs[0]["repo"], "demo-repo");
        assert_eq!(runs[0]["title"], "Fix widget parser");
        assert_eq!(runs[0]["machine"], "fedora");
    }
}


//! Fast, non-conversational state and model discovery for vendor coding programs, plus a small
//! persistent cache (`<EVA_HOME>/program-states.json`) so the first screen and `/model` never wait.
//!
//! Never reads vendor sign-in files or tokens, never sends a prompt, and always kills a hanging
//! child's process group after the timeout.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eva_acp::{Event, Failure, Offer, Rules, Talk};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog::{Agent, ProgramModel};
use crate::process::{acp_command, end_tree, hide_console_window, one_line, Pipe, PROBE_TIMEOUT};

/// File name inside `<EVA_HOME>`.
pub const CACHE_FILENAME: &str = "program-states.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignIn {
    Yes,
    No,
    /// The tool did not answer in time or answered in a way Eva does not recognize.
    #[default]
    Unclear,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CachedProgram {
    pub bin: PathBuf,
    pub sign_in: SignIn,
    pub models: Vec<ProgramModel>,
    pub version: String,
    pub said: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subscription: String,
    pub checked_at: u64,
}

#[derive(Clone, Debug)]
pub struct ProbeResult {
    pub agent: Agent,
    pub bin: PathBuf,
    pub sign_in: SignIn,
    pub models: Vec<ProgramModel>,
    pub version: String,
    pub said: String,
    pub subscription: String,
    pub checked_at: u64,
}

impl ProbeResult {
    pub fn into_cached(self) -> CachedProgram {
        CachedProgram {
            bin: self.bin,
            sign_in: self.sign_in,
            models: self.models,
            version: self.version,
            said: self.said,
            subscription: self.subscription,
            checked_at: self.checked_at,
        }
    }
}

/// Persistent cache of last-known program sign-in states and model lists. Never stores credentials.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Cache {
    pub programs: BTreeMap<String, CachedProgram>,
}

impl Cache {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(CACHE_FILENAME);
        std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn get(&self, agent: Agent, current_bin: &Path) -> Option<&CachedProgram> {
        let entry = self.programs.get(agent.id())?;
        (entry.bin == current_bin).then_some(entry)
    }

    /// Update one program's entry on disk, merging with any concurrent updates from other threads.
    pub fn save_one(data_dir: &Path, agent: Agent, entry: CachedProgram) {
        let path = data_dir.join(CACHE_FILENAME);
        let mut current = Self::load(data_dir);
        current.programs.insert(agent.id().to_string(), entry);
        let _ = std::fs::create_dir_all(data_dir);
        let Ok(bytes) = serde_json::to_vec_pretty(&current) else { return };
        let tmp = data_dir.join(format!(
            ".{CACHE_FILENAME}.{}.{}.tmp",
            std::process::id(),
            now_secs()
        ));
        if std::fs::write(&tmp, bytes).is_ok() {
            if std::fs::rename(&tmp, &path).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }

    /// Remove a cached program entry (e.g. when the binary is no longer installed).
    pub fn forget(data_dir: &Path, agent: Agent) {
        let path = data_dir.join(CACHE_FILENAME);
        let mut current = Self::load(data_dir);
        if current.programs.remove(agent.id()).is_none() {
            return;
        }
        let Ok(bytes) = serde_json::to_vec_pretty(&current) else { return };
        let tmp = data_dir.join(format!(
            ".{CACHE_FILENAME}.{}.{}.tmp",
            std::process::id(),
            now_secs()
        ));
        if std::fs::write(&tmp, bytes).is_ok() {
            if std::fs::rename(&tmp, &path).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Probe one installed program for its sign-in status and offered models without sending a prompt.
pub fn probe_one(agent: Agent, bin: &Path, eva_version: &str, timeout: Duration) -> ProbeResult {
    let checked_at = now_secs();
    let timeout = if timeout.is_zero() { PROBE_TIMEOUT } else { timeout };
    match agent {
        Agent::Claude => probe_claude(bin, timeout, checked_at),
        Agent::Antigravity => probe_antigravity(bin, eva_version, timeout, checked_at),
        Agent::Acp(_) => probe_acp(agent, bin, eva_version, timeout, checked_at),
    }
}

fn probe_claude(bin: &Path, timeout: Duration, checked_at: u64) -> ProbeResult {
    let mut res = ProbeResult {
        agent: Agent::Claude,
        bin: bin.to_path_buf(),
        sign_in: SignIn::Unclear,
        models: Vec::new(),
        version: String::new(),
        said: String::new(),
        subscription: String::new(),
        checked_at,
    };
    let started = Instant::now();
    let Some((ok, stdout, stderr)) = run_bounded(bin, &["auth", "status", "--json"], timeout) else {
        return res;
    };
    res.sign_in = read_status("claude", ok, &stdout, &stderr);
    if res.sign_in == SignIn::Yes {
        let left = timeout.saturating_sub(started.elapsed()).max(Duration::from_secs(3));
        if let Some((models, sub)) = probe_claude_initialize(bin, left) {
            res.models = models;
            res.subscription = sub;
        } else {
            res.models = claude_models();
        }
    } else if res.sign_in == SignIn::No {
        res.said = one_line(&String::from_utf8_lossy(&stderr), 200);
    }
    res
}

/// Ask Claude Code for its live model list and subscription type via `control_request: initialize`
/// without sending any message and without cost. Closes stdin immediately afterwards.
fn probe_claude_initialize(bin: &Path, timeout: Duration) -> Option<(Vec<ProgramModel>, String)> {
    let mut cmd = Command::new(bin);
    hide_console_window(&mut cmd);
    cmd.args([
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--permission-prompt-tool",
        "stdio",
    ])
    .current_dir(std::env::temp_dir())
    .env_remove("EVA_API_BEARER_TOKEN")
    .env(eva_worklevel::STARTED_BY_EVA_ENV, "1")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);

    let mut child = cmd.spawn().ok()?;
    let pid = child.id();
    let mut stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
            if tx.send(Some(String::from_utf8_lossy(&line).into_owned())).is_err() {
                return;
            }
        }
        let _ = tx.send(None);
    });

    let init = r#"{"type":"control_request","request_id":"a1","request":{"subtype":"initialize"}}"#;
    if writeln!(stdin, "{init}").and_then(|()| stdin.flush()).is_err() {
        drop(stdin);
        end_tree(pid);
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }

    let deadline = Instant::now() + timeout;
    let mut found = None;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left.min(Duration::from_millis(50))) {
            Ok(Some(raw)) => {
                let Ok(v) = serde_json::from_str::<Value>(raw.trim()) else { continue };
                if v.get("type").and_then(Value::as_str) == Some("control_response")
                    && v["response"]["request_id"].as_str() == Some("a1")
                {
                    found = parse_claude_initialize(&v);
                    break;
                }
            }
            Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }

    // Close stdin immediately so Claude Code exits cleanly without receiving any user message.
    drop(stdin);
    let stop_at = Instant::now() + Duration::from_millis(500);
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < stop_at {
        std::thread::sleep(Duration::from_millis(15));
    }
    end_tree(pid);
    let _ = child.kill();
    let _ = child.wait();
    found
}

/// Parse Claude Code's `control_response` to `initialize`, dropping `"default"`, sorting
/// `overflow: true` rows last, and leaving `default_effort` empty (unknown / user's own settings).
pub fn parse_claude_initialize(frame: &Value) -> Option<(Vec<ProgramModel>, String)> {
    let payload = frame.get("response")?.get("response")?;
    let subscription = payload
        .get("account")
        .and_then(|a| a.get("subscriptionType"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let arr = payload.get("models")?.as_array()?;
    let mut rows: Vec<(ProgramModel, bool)> = Vec::new();
    for item in arr {
        let Some(value) = item.get("value").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if value.is_empty() || value.eq_ignore_ascii_case("default") || !valid_model(value) {
            continue;
        }
        let resolved = item
            .get("resolvedModel")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let label = item
            .get("displayName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
            .unwrap_or(value)
            .to_string();
        let efforts: Vec<String> = item
            .get("supportedEffortLevels")
            .and_then(Value::as_array)
            .map(|levels| {
                levels
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let context = item.get("contextWindow").and_then(Value::as_u64);
        let overflow = item.get("overflow").and_then(Value::as_bool).unwrap_or(false);
        rows.push((
            ProgramModel {
                id: value.to_string(),
                label,
                resolved,
                efforts,
                // Claude Code's default effort comes from the person's own settings, not Eva.
                default_effort: String::new(),
                context,
            },
            overflow,
        ));
    }
    if rows.is_empty() {
        return None;
    }
    rows.sort_by_key(|(_, overflow)| *overflow);
    Some((rows.into_iter().map(|(m, _)| m).collect(), subscription))
}

fn probe_antigravity(bin: &Path, eva_version: &str, timeout: Duration, checked_at: u64) -> ProbeResult {
    let mut res = ProbeResult {
        agent: Agent::Antigravity,
        bin: bin.to_path_buf(),
        sign_in: SignIn::Unclear,
        models: Vec::new(),
        version: String::new(),
        said: String::new(),
        subscription: String::new(),
        checked_at,
    };
    let Some((ok, stdout, stderr)) = run_bounded(bin, &["login", "--status"], timeout) else {
        return res;
    };
    res.sign_in = read_status("agy", ok, &stdout, &stderr);
    if res.sign_in != SignIn::Yes {
        if res.sign_in == SignIn::No {
            res.said = one_line(&String::from_utf8_lossy(&stderr), 200);
        }
        return res;
    }
    if let Some((true, out, _)) = run_bounded(bin, &["models"], timeout) {
        res.models = parse_agy_models(&String::from_utf8_lossy(&out));
    }
    if res.models.is_empty() {
        // Fallback for stand-ins or versions whose models come from `agy acp`.
        let acp = probe_acp(Agent::Antigravity, bin, eva_version, timeout, checked_at);
        if !acp.models.is_empty() {
            let offers: Vec<Offer> = acp
                .models
                .into_iter()
                .map(|m| Offer { id: m.id, name: m.label })
                .collect();
            res.models = fold_agy_offers(&offers);
        }
        if !acp.version.is_empty() {
            res.version = acp.version;
        }
    }
    res
}

/// Ask an ACP agent for its state and models by opening a session in an empty temp dir and closing
/// immediately without sending a prompt.
pub fn probe_acp(
    agent: Agent,
    bin: &Path,
    eva_version: &str,
    timeout: Duration,
    checked_at: u64,
) -> ProbeResult {
    let mut res = ProbeResult {
        agent,
        bin: bin.to_path_buf(),
        sign_in: SignIn::Unclear,
        models: Vec::new(),
        version: String::new(),
        said: String::new(),
        subscription: String::new(),
        checked_at,
    };
    let Ok(empty) = tempfile::Builder::new().prefix("eva-look-").tempdir() else {
        return res;
    };
    let talk = Talk::new(&empty.path().to_string_lossy(), eva_version, false);
    let mut pipe = match Pipe::start(acp_command(agent, bin, empty.path()), talk, true) {
        Ok(pipe) => pipe,
        Err(why) => {
            res.said = one_line(&why, 300);
            return res;
        }
    };
    let deadline = Instant::now() + timeout;
    'wait: loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            pipe.kill();
            return res;
        }
        let Ok(events) = pipe.until(left, &|| false) else {
            break 'wait;
        };
        for event in events {
            match event {
                Event::Hello(hello) => {
                    res.version = one_line(&hello.version, 60);
                    pipe.talk.open(Rules::default());
                    if pipe.send().is_err() {
                        break 'wait;
                    }
                }
                Event::Opened(at) => {
                    res.sign_in = SignIn::Yes;
                    res.models = models_from_offers(&at.models);
                    break 'wait;
                }
                Event::NotOpened(why) => {
                    if let Failure::SignIn(_) = why {
                        res.sign_in = SignIn::No;
                    }
                    if let Failure::Said(said) = why {
                        res.said = one_line(&said, 300);
                    }
                    break 'wait;
                }
                _ => {}
            }
        }
    }
    pipe.finish();
    res
}

pub fn models_from_offers(offers: &[Offer]) -> Vec<ProgramModel> {
    offers
        .iter()
        .map(|offer| ProgramModel {
            id: offer.id.clone(),
            label: offer.name.clone(),
            resolved: String::new(),
            efforts: Vec::new(),
            default_effort: String::new(),
            context: None,
        })
        .collect()
}

/// Claude Code's fallback model aliases when `initialize` fails. Default effort is left empty so
/// Eva shows `"default"` and respects the person's own Claude Code settings.
pub fn claude_models() -> Vec<ProgramModel> {
    let efforts: Vec<String> = eva_router::EFFORT_LEVELS
        .iter()
        .map(|level| (*level).to_string())
        .collect();
    [
        ("opus", "Opus", Some(1_000_000)),
        ("sonnet", "Sonnet", Some(1_000_000)),
        ("haiku", "Haiku", Some(1_000_000)),
        ("fable", "Fable", Some(1_000_000)),
    ]
    .into_iter()
    .map(|(id, label, context)| ProgramModel {
        id: id.into(),
        label: label.into(),
        resolved: String::new(),
        efforts: efforts.clone(),
        default_effort: String::new(),
        context,
    })
    .collect()
}

/// Whether `id` is a safe model identifier (never option-like or containing control chars).
pub fn valid_model(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && id.len() <= 160
        && !id.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Parse `agy models` tab-separated output, folding trailing `-<effort>` suffixes into one row per
/// model with its effort levels and default effort.
pub fn parse_agy_models(listing: &str) -> Vec<ProgramModel> {
    fold_agy_pairs(listing.lines().filter_map(|line| line.split_once('\t')))
}

/// Fold ACP [`Offer`] rows reported by Antigravity (e.g. 23 rows with `-low`/`-medium`/`-high`
/// suffixes) into one [`ProgramModel`] per base model with its effort levels and default effort.
pub fn fold_agy_offers(offers: &[Offer]) -> Vec<ProgramModel> {
    fold_agy_pairs(offers.iter().map(|o| (o.id.as_str(), o.name.as_str())))
}

/// Merge newly observed Antigravity ACP offers into any cached models: folds suffixed offers into
/// base models, and preserves cached effort levels when ACP reported base models without suffixes.
pub fn merge_agy_models(existing: &[ProgramModel], offers: &[Offer]) -> Vec<ProgramModel> {
    let mut folded = fold_agy_offers(offers);
    if folded.is_empty() {
        return existing.to_vec();
    }
    let incoming_has_efforts = folded.iter().any(|m| !m.efforts.is_empty());
    if !incoming_has_efforts && existing.iter().any(|m| !m.efforts.is_empty()) {
        for model in &mut folded {
            if let Some(prev) = existing.iter().find(|e| e.id == model.id) {
                model.efforts = prev.efforts.clone();
                model.default_effort = prev.default_effort.clone();
                if model.context.is_none() {
                    model.context = prev.context;
                }
            }
        }
    }
    folded
}

fn fold_agy_pairs<'a>(pairs: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<ProgramModel> {
    let mut models: Vec<(String, String, Vec<&'static str>)> = Vec::new();
    for (id, label) in pairs {
        let (id, label) = (id.trim(), label.trim());
        if !valid_model(id) || label.chars().any(char::is_control) {
            continue;
        }
        let level = eva_router::EFFORT_LEVELS
            .into_iter()
            .find(|level| id.strip_suffix(level).is_some_and(|rest| rest.ends_with('-')));
        let base = level.map_or(id, |level| &id[..id.len() - level.len() - 1]);
        let name = label
            .rsplit_once(" (")
            .filter(|_| level.is_some())
            .map_or(label, |(name, _)| name);
        match models.iter_mut().find(|(known, _, _)| known == base) {
            Some((_, _, levels)) => levels.extend(level),
            None => models.push((base.to_owned(), name.to_owned(), level.into_iter().collect())),
        }
    }
    models
        .into_iter()
        .map(|(id, label, found)| {
            let efforts: Vec<String> = eva_router::EFFORT_LEVELS
                .into_iter()
                .filter(|l| found.contains(l))
                .map(str::to_string)
                .collect();
            let default_effort = if efforts.iter().any(|e| e == "medium") {
                "medium".into()
            } else {
                efforts.first().cloned().unwrap_or_default()
            };
            ProgramModel {
                id,
                label,
                resolved: String::new(),
                efforts,
                default_effort,
                context: None,
            }
        })
        .collect()
}

/// Parse a CLI's status command output. Only a clear answer counts as signed in or out.
pub fn read_status(agent: &str, success: bool, stdout: &[u8], stderr: &[u8]) -> SignIn {
    let json: Value = serde_json::from_slice(stdout).unwrap_or(Value::Null);
    let says = |text: &str| {
        [stdout, stderr]
            .iter()
            .any(|bytes| String::from_utf8_lossy(bytes).to_ascii_lowercase().contains(text))
    };
    match agent {
        "claude" => match json["loggedIn"].as_bool() {
            Some(true) => SignIn::Yes,
            Some(false) => SignIn::No,
            None => SignIn::Unclear,
        },
        "pi" => match json["status"].as_str() {
            Some("ready") => SignIn::Yes,
            Some("not_ready") => SignIn::No,
            _ => SignIn::Unclear,
        },
        _ if success => SignIn::Yes,
        "codex" if says("not logged in") => SignIn::No,
        "agy" if says("not signed in") => SignIn::No,
        _ => SignIn::Unclear,
    }
}

/// Run a short status/list command in `temp_dir()` with a strict deadline and process-group kill.
fn run_bounded(bin: &Path, args: &[&str], timeout: Duration) -> Option<(bool, Vec<u8>, Vec<u8>)> {
    let mut cmd = Command::new(bin);
    hide_console_window(&mut cmd);
    cmd.args(args)
        .current_dir(std::env::temp_dir())
        .env_remove("EVA_API_BEARER_TOKEN")
        .env(eva_worklevel::STARTED_BY_EVA_ENV, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().ok()?;
    let pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stdout {
            let _ = s.take(256 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stderr {
            let _ = s.take(64 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                end_tree(pid);
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => {
                end_tree(pid);
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    status.map(|st| (st.success(), stdout, stderr))
}

//! A Pi turn gets a disposable home and empty working directory. Only the
//! model relay knows the API account. Pi never opens the host's agent profile.
use super::{omp, Bridge};
use crate::route::BinEnv;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(any(windows, test))]
mod managed;

pub(crate) const CHOOSE: &str = if cfg!(unix) {
    "Open Models to choose an API connection or a Pi sign-in and model."
} else {
    "Choose a saved API connection for Pi Chat in Models."
};
const FAILED: &str = "Could not prepare a private Pi Chat folder.";
const MISSING: &str = "Install Pi on the computer running Eva or set WB_PI_BIN to its full path.";
const PROVIDER: &str = "eva-connection";

pub(crate) fn checked_bin(env: &BinEnv, found: Option<PathBuf>) -> Result<PathBuf, &'static str> {
    // An explicitly configured location must never silently select a different Pi.
    let requested = env
        .overrides
        .get("WB_PI_BIN")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let path = found.ok_or(MISSING)?;
    if requested.is_some_and(|p| Path::new(p) != path) {
        return Err(MISSING);
    }
    if !path.is_absolute() || !path.is_file() {
        return Err(MISSING);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !path
            .metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
        {
            return Err(MISSING);
        }
    }
    #[cfg(windows)]
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        return managed::resolve(env, &path, local.as_deref())
            .map(|install| install.entry)
            .ok_or(managed::MISSING);
    }
    Ok(path)
}

pub(crate) fn command(bin: &Path) -> Result<Command, &'static str> {
    #[cfg(windows)]
    if !bin.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
        let env = BinEnv::from_process();
        let shim = env.resolve("pi").ok_or(MISSING)?;
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        return managed::resolve(&env, &shim, local.as_deref())
            .ok_or(managed::MISSING)?
            .command(bin);
    }
    Ok(Command::new(bin))
}

// Pi reports the provider and model on assistant records. Reject a switched
// provider even when the child already obtained one answer through the relay.
pub(crate) fn matches_model(frame: &serde_json::Value, model: &str) -> bool {
    matches_route(frame, PROVIDER, model)
}

fn matches_route(frame: &serde_json::Value, provider: &str, model: &str) -> bool {
    let messages = frame["messages"].as_array().into_iter().flatten();
    let mut confirmed = false;
    for msg in frame.get("message").into_iter().chain(messages) {
        if msg["role"] == "assistant" {
            if msg["provider"] != provider || msg["model"] != model {
                return false;
            }
            confirmed = true;
        }
    }
    frame["type"] != "agent_end" || confirmed
}

// Named Pi has no tools and no relay to confirm its upstream. Only publish
// text from a completed, provider- and model-matched turn after a clean exit.
pub(crate) fn signed_in_reply(frame: &serde_json::Value, provider: &str, model: &str) -> Result<Option<String>, ()> {
    let kind = frame["type"].as_str().ok_or(())?;
    if !matches_route(frame, provider, model) || kind.starts_with("tool")
        || kind == "error" || frame["message"]["role"] == "toolResult" {
        return Err(());
    }
    if kind != "agent_end" {
        return Ok(None);
    }
    let mut answer = String::new();
    for msg in frame["messages"].as_array().ok_or(())? {
        if msg["role"] == "user" {
            continue;
        }
        if msg["role"] != "assistant" || !matches!(msg["stopReason"].as_str(), Some("stop" | "length"))
            || !msg["errorMessage"].is_null() {
            return Err(());
        }
        for part in msg["content"].as_array().ok_or(())? {
            match part["type"].as_str() {
                Some("text") => answer.push_str(part["text"].as_str().ok_or(())?),
                Some("thinking") => (),
                _ => return Err(()),
            }
        }
    }
    if answer.trim().is_empty() { return Err(()); }
    Ok(Some(answer))
}

pub(crate) fn prepare(
    cmd: &mut Command,
    bridge: &Bridge,
) -> Result<(omp::RunHome, PathBuf), String> {
    if !Path::new(cmd.get_program()).is_absolute() || omp::relay_segment(&bridge.base).is_none() {
        return Err(FAILED.into());
    }
    // Node's realpath can reject the Windows verbatim prefix on HOME and
    // --agent-dir. Only use the ordinary path if it resolves to the same
    // private relay directory the server already verified.
    #[cfg(windows)]
    let home = managed::profile_path(&bridge.home, bridge.chat_bin.as_deref()).ok_or(FAILED)?;
    #[cfg(not(windows))]
    let home = &bridge.home;
    let dir = home.join(format!("run-{}", uuid::Uuid::new_v4().simple()));
    omp::private_dir(&dir).map_err(|_| FAILED)?;
    let run = omp::RunHome(dir);
    let agent = run.0.join("agent");
    let cwd = run.0.join("workspace");
    for path in [&agent, &cwd, &run.0.join("tmp")] {
        omp::private_dir(path).map_err(|_| FAILED)?;
    }

    // Pi requires a provider key field. This constant has no privileges, and
    // the relay discards all inbound headers. The relay pins the real account,
    // model and saved effort, including when Pi does not know that effort.
    let model = bridge.model();
    let config = json!({"providers":{(PROVIDER):{
        "baseUrl":bridge.base, "api":"openai-completions", "apiKey":"local-placeholder",
        "models":[{"id":model, "name":model, "reasoning":false,
                   "contextWindow":bridge.context_window, "maxTokens":super::limits::output(bridge.context_window)}]
    }}});
    omp::private_file(&agent.join("models.json"), &config.to_string()).map_err(|_| FAILED)?;
    omp::private_file(
        &agent.join("settings.json"),
        &json!({"retry":{"enabled":false},"compaction":{"enabled":false}}).to_string(),
    )
    .map_err(|_| FAILED)?;
    omp::isolate(cmd, &run, &cwd)?;
    cmd.current_dir(&cwd)
        .env("PI_CODING_AGENT_DIR", &agent)
        .env("PI_OFFLINE", "1")
        .env("CI", "1")
        .arg("--agent-dir")
        .arg(&agent)
        .args([
            "--provider",
            PROVIDER,
            "--model",
            model,
            "--thinking",
            "off",
        ]);
    #[cfg(unix)]
    {
        // npm's Pi uses /usr/bin/env node. Include only that interpreter's
        // directory and system tools, not the daemon's full PATH.
        let node = BinEnv::from_process()
            .resolve("node")
            .filter(|p| p.is_absolute());
        if let Some(dir) = node.as_deref().and_then(Path::parent) {
            let paths = std::env::join_paths([dir, Path::new("/usr/bin"), Path::new("/bin")])
                .map_err(|_| FAILED)?;
            cmd.env("PATH", paths);
        }
    }
    Ok((run, agent))
}

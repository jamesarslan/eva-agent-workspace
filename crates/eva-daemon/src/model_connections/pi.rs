//! A Pi turn gets a disposable home and empty working directory. Only the
//! model relay knows the API account. Pi never opens the host's agent profile.
use super::{omp, Bridge};
use crate::route::BinEnv;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) const CHOOSE: &str = "Choose a saved API connection for Pi Chat in Models.";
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
        return Err("Pi Chat requires the standalone pi.exe on Windows.");
    }
    Ok(path)
}

// Pi reports the provider and model on assistant records. Reject a switched
// provider even when the child already obtained one answer through the relay.
pub(crate) fn matches_model(frame: &serde_json::Value, model: &str) -> bool {
    let messages = frame["messages"].as_array().into_iter().flatten();
    let mut confirmed = false;
    for msg in frame.get("message").into_iter().chain(messages) {
        if msg["role"] == "assistant" {
            if msg["provider"] != PROVIDER || msg["model"] != model {
                return false;
            }
            confirmed = true;
        }
    }
    frame["type"] != "agent_end" || confirmed
}

pub(crate) fn prepare(
    cmd: &mut Command,
    bridge: &Bridge,
) -> Result<(omp::RunHome, PathBuf), String> {
    if !Path::new(cmd.get_program()).is_absolute() || omp::relay_segment(&bridge.base).is_none() {
        return Err(FAILED.into());
    }
    let dir = bridge
        .home
        .join(format!("run-{}", uuid::Uuid::new_v4().simple()));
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
                   "contextWindow":32768, "maxTokens":4096}]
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

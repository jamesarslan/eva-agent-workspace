//! Validate the vendor's public status output. No diagnostic text or raw
//! account identifiers leave this module.
use super::*;
use std::process::Stdio;
use tokio::io::AsyncReadExt;
use tokio::time::timeout;

pub(super) fn subject(
    provider: &str,
    identity: Option<&str>,
    workspace: Option<&str>,
) -> Result<Identity> {
    let valid =
        |s: &str| !s.trim().is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control);
    let primary = identity.filter(|v| valid(v)).ok_or(SIGN_IN)?;
    let key = match workspace.filter(|s| !s.is_empty()) {
        Some(value) if valid(value) => format!("{primary}\n{value}"),
        Some(_) => return Err(SIGN_IN),
        None => primary.to_owned(),
    };
    Ok(Identity {
        provider: provider.to_owned(),
        key,
    })
}

fn parse(agent: &str, output: &[u8], home: &Path) -> Result<Identity> {
    if agent == "freehand" {
        let s = std::str::from_utf8(output).map_err(|_| SIGN_IN)?;
        let mut lines = s.lines();
        let key = lines
            .next()
            .and_then(|l| l.strip_prefix("Signed in with ChatGPT as "));
        if !s.lines().any(|l| l.starts_with("Using ChatGPT plan ·"))
            || !s.lines().any(|l| l.starts_with("No API keys ("))
            || s.lines().any(|l| l.starts_with("API key "))
            || !s
                .lines()
                .any(|l| l == "Provider of new sessions: openai-responses")
        {
            return Err(SIGN_IN);
        }
        return subject("chatgpt", key, None);
    }
    let v: Value = serde_json::from_slice(output).map_err(|_| SIGN_IN)?;
    match agent {
        // Claude Code added configDirectory in 2.1.268. Never accept a
        // subscription without confirming its selected profile directory.
        "claude"
            if v["loggedIn"] == true
                && v["authMethod"] == "claude.ai"
                && v.get("configDirectory").is_none() =>
        {
            Err(CLAUDE_UPDATE)
        }
        "claude"
            if v["loggedIn"] == true
                && v["authMethod"] == "claude.ai"
                && v["configDirectory"]
                    .as_str()
                    .is_some_and(|p| Path::new(p) == home)
                && !v
                    .get("apiKeySource")
                    .is_some_and(|k| !k.is_null() && k != "none") =>
        {
            subject("claude.ai", v["email"].as_str(), v["orgId"].as_str())
        }
        "omp" => {
            let rows = v["accounts"].as_array().ok_or(SIGN_IN)?;
            let account = match rows.as_slice() {
                [] => return Err(NO_OMP_OAUTH),
                [one] => one,
                _ => return Err(MANY),
            };
            let provider = account["provider"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 64
                        && s.as_bytes()[0].is_ascii_alphanumeric()
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                })
                .ok_or(SIGN_IN)?;
            subject(
                provider,
                account["identityKey"].as_str(),
                account["orgName"].as_str(),
            ).map_err(|_| OMP_UNVERIFIED)
        }
        _ => Err(SIGN_IN),
    }
}

pub(super) async fn probe(db: &EvaDb, row: &Row, bin: &Path) -> Result<Identity> {
    if row.agent == "pi" {
        // A status-only check cannot promote a new or cancelled Pi profile.
        if row.fingerprint.is_none() {
            pi::version(db, row, bin).await?;
            return Err(pi::SIGN_IN);
        }
        return pi::status(db, row, bin).await;
    }
    let mut cmd = row.command(db, bin)?;
    if row.agent == "codex" {
        return timeout(Duration::from_secs(15), codex::status(cmd))
            .await
            .map_err(|_| TIMEOUT)?;
    }
    match row.agent.as_str() {
        "omp" => cmd.args(["usage", "accounts", "--json", "--no-extensions"]),
        "claude" => cmd.args(["auth", "status", "--json"]),
        "freehand" => cmd.arg("status"),
        _ => return Err(INVALID),
    };
    let home = cmd
        .get_envs()
        .find_map(|(k, v)| {
            (k == "CLAUDE_CONFIG_DIR")
                .then_some(v)
                .flatten()
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| db.data_dir());
    parse(&row.agent, &output(cmd).await?, &home)
}

pub(super) async fn output(mut cmd: Command) -> Result<Vec<u8>> {
    crate::hide_console_window(&mut cmd);
    cmd.stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    let mut child = tokio::process::Command::from(cmd)
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| NOT_INSTALLED)?;
    timeout(Duration::from_secs(15), async {
        const MAX: u64 = 128 * 1024;
        let mut buf = Vec::new();
        let size = child
            .stdout
            .take()
            .ok_or(SIGN_IN)?
            .take(MAX + 1)
            .read_to_end(&mut buf)
            .await
            .map_err(|_| SIGN_IN)?;
        if size as u64 > MAX || !child.wait().await.is_ok_and(|s| s.success()) {
            return Err(SIGN_IN);
        }
        Ok(buf)
    })
    .await
    .map_err(|_| TIMEOUT)?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn older_claude_status_requires_an_update_without_accepting_the_account() {
        let home = std::env::temp_dir();
        let mut reply = json!({"loggedIn":true,"authMethod":"claude.ai","email":"example"});
        let read = |v: &Value| parse("claude", &serde_json::to_vec(v).unwrap(), &home);
        assert!(matches!(read(&reply), Err(CLAUDE_UPDATE)));
        reply["loggedIn"] = json!(false);
        assert!(matches!(read(&reply), Err(SIGN_IN)));
        reply["loggedIn"] = json!(true);
        reply["configDirectory"] = json!("elsewhere");
        assert!(matches!(read(&reply), Err(SIGN_IN)));
        reply["configDirectory"] = json!(home);
        assert!(read(&reply).is_ok());
    }
    #[test]
    fn only_a_single_native_sign_in_matches_the_requested_profile() {
        let home = std::env::temp_dir();
        let claude = json!({"loggedIn":true,"authMethod":"claude.ai","configDirectory":home,"email":"sample"});
        let matches = |v: &Value| parse("claude", &serde_json::to_vec(v).unwrap(), &home).is_ok();
        assert!(matches(&claude));
        for (k, v) in [
            ("authMethod", json!("api_key")),
            ("loggedIn", json!(false)),
            ("configDirectory", json!("elsewhere")),
            ("apiKeySource", json!("environment")),
        ] {
            let mut other = claude.clone();
            other[k] = v;
            assert!(!matches(&other));
        }
        let omp = |s: &str| parse("omp", s.as_bytes(), &home);
        assert!(
            omp(r#"{"accounts":[{"provider":"openai-codex","identityKey":"example"}]}"#).is_ok()
        );
        assert!(matches!(omp(r#"{"accounts":[{},{}]}"#), Err(MANY)));
        assert!(matches!(omp(r#"{"accounts":[]}"#), Err(NO_OMP_OAUTH)));
        assert!(matches!(omp(r#"{"accounts":[{"provider":"vendor","identityKey":null}]}"#), Err(OMP_UNVERIFIED)));
        assert!(omp(r#"{"accounts":[{"provider":"--model","identityKey":"sample"}]}"#).is_err());
        let plan="Signed in with ChatGPT as sample\nUsing ChatGPT plan · Manage usage\nNo API keys (none)\nProvider of new sessions: openai-responses\n";
        let freehand = |s: &str| parse("freehand", s.as_bytes(), &home);
        assert!(freehand(plan).is_ok());
        assert!(freehand(&format!("{plan}API key A: saved")).is_err());
        assert!(freehand(&plan.replace("openai-responses", "openai-chat")).is_err());
        assert!(freehand(&plan.replace("Using ChatGPT plan", "Plan unavailable")).is_err());
    }
}

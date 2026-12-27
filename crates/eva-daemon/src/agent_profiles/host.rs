//! The default route: a vendor's own tool with the sign-in it already has on this computer.
//! Nothing here runs because a page opened. The owner picks the agent, presses Recheck or sends
//! a message, and Eva asks the tool's own status command. Codex is also asked when Eva starts,
//! because Eva Native uses its sign-in ([`super::lent`]). Only a state and a time are kept.
use super::*;
use std::collections::BTreeMap;
use std::process::{Output, Stdio};

use crate::agent_cli_chat::CliAgentKind;
use eva_acp::Program;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SignIn {
    Yes,
    No,
    /// The tool did not answer, or answered in a way Eva does not know.
    Unclear,
}

#[derive(Clone, Default)]
struct Seen {
    sign_in: Option<(SignIn, i64)>,
    models: Vec<Value>,
    /// Only of an agent that speaks the Agent Client Protocol.
    version: String,
    said: String,
}

/// By program path, so an updated or replaced installation starts again as "not checked".
static SEEN: Mutex<BTreeMap<PathBuf, Seen>> = Mutex::new(BTreeMap::new());

fn seen<T>(bin: &Path, change: impl FnOnce(&mut Seen) -> T) -> T {
    let mut all = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    change(all.entry(bin.to_path_buf()).or_default())
}

/// The program a chat on the default route starts, so the check asks about the same sign-in.
fn program(agent: &str) -> Option<PathBuf> {
    let name = Program::parse(agent).map_or(agent, |program| program.binary());
    crate::freehand_chat::resolve_cli_bin(&BinEnv::from_process(), name)
}

pub(crate) fn is_checked_agent(agent: &str) -> bool {
    matches!(agent, "codex" | "claude" | "agy" | "pi") || Program::parse(agent).is_some()
}

/// Remember what a finished chat showed about the sign-in.
pub(crate) fn note(bin: &Path, sign_in: SignIn) {
    seen(bin, |s| s.sign_in = Some((sign_in, chrono::Utc::now().timestamp())));
}

/// Keep the models that an agent named when a conversation opened.
pub(crate) fn remember(bin: &Path, models: &[eva_acp::Offer]) {
    let models = models.iter().map(|model| json!({"id":model.id,"label":model.name,"efforts":[],"default_effort":""})).collect();
    seen(bin, |s| s.models = models);
}

/// What Eva already knows. Never starts a program.
pub(crate) fn view(agent: &str) -> Value {
    program(agent).map_or_else(
        || json!({"installed":false,"sign_in":"missing","checked_at":null,"models":[]}),
        |bin| view_of(agent, &bin),
    )
}

/// The state of an installed program and what it means, without starting it.
pub(crate) fn state(bin: &Path) -> (&'static str, &'static str) {
    match seen(bin, |s| s.sign_in) {
        None => ("not_checked", "Installed. Sign-in not checked."),
        Some((SignIn::Yes, _)) => ("signed_in", "Installed and signed in."),
        Some((SignIn::No, _)) => ("signed_out", "Installed, but not signed in."),
        Some((SignIn::Unclear, _)) => ("unclear", "Installed. Eva could not check the sign-in."),
    }
}

pub(super) fn view_of(agent: &str, bin: &Path) -> Value {
    let known = seen(bin, |s| s.clone());
    let (state, _) = state(bin);
    let models = if agent == "claude" { claude_models() } else { known.models };
    json!({"installed":true,"sign_in":state,"checked_at":known.sign_in.map(|(_, at)| at),"models":models,"version":known.version,"said":known.said})
}

pub(super) async fn recheck_sign_in(agent: &str, bin: &Path) -> SignIn {
    let answer = sign_in(agent, bin).await;
    if answer == SignIn::No {
        seen(bin, |s| s.models.clear());
    }
    answer
}

/// Ask the tool whether it is signed in and which models it offers. The model list is kept until
/// `recheck`, because it changes only with the tool or the account.
pub(crate) async fn check(agent: &str, recheck: bool) -> Result<Value> {
    if !is_checked_agent(agent) {
        return Err(INVALID);
    }
    let Some(bin) = program(agent) else { return Ok(view(agent)) };
    sign_in(agent, &bin).await;
    if Program::parse(agent).is_some() {
        return Ok(view_of(agent, &bin));
    }
    if recheck || seen(&bin, |s| s.models.is_empty()) {
        if let Ok(models) = models(agent, &bin).await {
            seen(&bin, |s| s.models = models);
        }
    }
    Ok(view_of(agent, &bin))
}

/// Whether this agent needs a sign-in before its default route can answer. Asks the tool again
/// unless the last answer was a clear yes.
pub(crate) async fn needs_sign_in(agent: &str) -> bool {
    let Some(bin) = program(agent).filter(|_| is_checked_agent(agent)) else { return false };
    if seen(&bin, |s| matches!(s.sign_in, Some((SignIn::Yes, _)))) {
        return false;
    }
    sign_in(agent, &bin).await == SignIn::No
}

async fn sign_in(agent: &str, bin: &Path) -> SignIn {
    if let Some(program) = Program::parse(agent) {
        // Opening a conversation tells the sign-in and the models at once, for all of them alike.
        let path = bin.to_path_buf();
        let Ok(looked) = tokio::task::spawn_blocking(move || crate::acp_agents::look(program, &path)).await else { return SignIn::Unclear };
        remember(bin, &looked.models);
        seen(bin, |s| (s.version, s.said) = (looked.version, looked.said));
        note(bin, looked.sign_in);
        return looked.sign_in;
    }
    let answer = if agent == "pi" {
        // Pi signs in per provider. One ready provider is enough.
        let mut found = SignIn::No;
        for provider in pi::PROVIDERS {
            match status_of(agent, bin, &["auth", "check", "--provider", provider, "--json"]).await {
                SignIn::Yes => {
                    found = SignIn::Yes;
                    break;
                }
                SignIn::Unclear => found = SignIn::Unclear,
                SignIn::No => (),
            }
        }
        found
    } else {
        let args: &[&str] = match agent {
            "codex" => &["login", "status"],
            "claude" => &["auth", "status", "--json"],
            _ => &["login", "--status"],
        };
        status_of(agent, bin, args).await
    };
    note(bin, answer);
    answer
}

async fn status_of(agent: &str, bin: &Path, args: &[&str]) -> SignIn {
    match run(bin, args).await {
        Some(out) => read_status(agent, &out),
        None => SignIn::Unclear,
    }
}

/// Only a clear answer counts. A crash, a timeout or new wording is never "signed out".
fn read_status(agent: &str, out: &Output) -> SignIn {
    let json: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    let says = |text: &str| {
        [&out.stdout, &out.stderr].iter()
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
        _ if out.status.success() => SignIn::Yes,
        "codex" if says("not logged in") => SignIn::No,
        "agy" if says("not signed in") => SignIn::No,
        _ => SignIn::Unclear,
    }
}

async fn run(bin: &Path, args: &[&str]) -> Option<Output> {
    let mut cmd = Command::new(bin);
    crate::hide_console_window(&mut cmd);
    // The same environment as a chat, away from any project's own settings.
    cmd.args(args)
        .current_dir(std::env::temp_dir())
        .env_remove("EVA_API_BEARER_TOKEN")
        .stdin(Stdio::null());
    let child = tokio::process::Command::from(cmd).kill_on_drop(true).output();
    tokio::time::timeout(Duration::from_secs(15), child).await.ok()?.ok()
}

async fn models(agent: &str, bin: &Path) -> Result<Vec<Value>> {
    match agent {
        "codex" => {
            let mut cmd = Command::new(bin);
            crate::hide_console_window(&mut cmd);
            cmd.current_dir(std::env::temp_dir()).env_remove("EVA_API_BEARER_TOKEN");
            Ok(codex::models(cmd).await?.iter().map(codex::Model::view).collect())
        }
        "agy" => {
            let out = run(bin, &["models"]).await.filter(|out| out.status.success()).ok_or(TIMEOUT)?;
            Ok(agy_models(&String::from_utf8_lossy(&out.stdout)))
        }
        _ => Ok(Vec::new()),
    }
}

/// Claude Code's own aliases. They follow the newest model of each family, so Eva never names a
/// version that the account may not have.
pub(super) fn claude_models() -> Vec<Value> {
    [("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku"), ("fable", "Fable")]
        .map(|(id, label)| json!({"id":id,"label":label,"efforts":eva_router::EFFORT_LEVELS,"default_effort":""}))
        .into()
}

/// Antigravity lists one row per model and level, such as `gemini-4-neon-high`. Show each model
/// once with its levels; [`super::choice`] puts the two together again.
fn agy_models(listing: &str) -> Vec<Value> {
    let mut models: Vec<(String, String, Vec<&'static str>)> = Vec::new();
    for line in listing.lines() {
        let Some((id, label)) = line.split_once('\t') else { continue };
        if !codex::valid_model(id) || label.chars().any(char::is_control) {
            continue;
        }
        let level = eva_router::EFFORT_LEVELS.into_iter()
            .find(|level| id.strip_suffix(level).is_some_and(|rest| rest.ends_with('-')));
        let base = level.map_or(id, |level| &id[..id.len() - level.len() - 1]);
        let name = label.rsplit_once(" (").filter(|_| level.is_some()).map_or(label, |(name, _)| name);
        match models.iter_mut().find(|(known, _, _)| known == base) {
            Some((_, _, levels)) => levels.extend(level),
            None => models.push((base.to_owned(), name.to_owned(), level.into_iter().collect())),
        }
    }
    models.into_iter().map(|(id, label, found)| {
        let efforts: Vec<_> = eva_router::EFFORT_LEVELS.into_iter().filter(|l| found.contains(l)).collect();
        let default = eva_turns::preferred_effort(&efforts);
        json!({"id":id,"label":label,"efforts":efforts,"default_effort":default})
    }).collect()
}

/// What a failed reply says when the cause is a missing sign-in. The vendor's own text stays out.
pub(crate) fn signed_out_sentence(kind: CliAgentKind, account: bool) -> String {
    match (kind, account) {
        (_, true) => format!("{} needs you to sign in to the selected account again. No other account was tried.", kind.label()),
        (CliAgentKind::Acp(program), _) => crate::acp_agents::signed_out(program),
        (CliAgentKind::Omp, _) => "OMP has no usable model yet. Sign in to a provider in OMP, or choose a model.".into(),
        _ => format!("{} is not signed in on this computer.", kind.label()),
    }
}

/// The agent a sentence from [`signed_out_sentence`] is about, and whether it was a saved account.
pub(crate) fn signed_out(sentence: &str) -> Option<(&'static str, bool)> {
    CliAgentKind::all()
        .flat_map(|kind| [(kind, false), (kind, true)])
        .find(|(kind, account)| signed_out_sentence(*kind, *account) == sentence)
        .map(|(kind, account)| (kind.id(), account))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn output(code: i32, stdout: &str, stderr: &str) -> Output {
        use std::os::unix::process::ExitStatusExt;
        Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_a_clear_answer_means_signed_in_or_out() {
        for (agent, code, stdout, stderr, expected) in [
            ("codex", 0, "", "Logged in using ChatGPT", SignIn::Yes),
            ("codex", 1, "", "Not logged in", SignIn::No),
            ("codex", 1, "", "Error loading config.toml", SignIn::Unclear),
            ("claude", 0, r#"{"loggedIn":true,"authMethod":"api_key"}"#, "", SignIn::Yes),
            ("claude", 1, r#"{"loggedIn":false}"#, "", SignIn::No),
            ("claude", 1, "", "unknown command 'auth'", SignIn::Unclear),
            ("agy", 0, "", "", SignIn::Yes),
            ("agy", 1, "", "Error: not signed in; run 'agy login' to sign in", SignIn::No),
            ("agy", 1, "", "network unreachable", SignIn::Unclear),
            ("pi", 0, r#"{"status":"ready"}"#, "", SignIn::Yes),
            ("pi", 1, r#"{"status":"not_ready"}"#, "", SignIn::No),
            ("pi", 2, r#"{"status":"invalid"}"#, "", SignIn::Unclear),
        ] {
            assert_eq!(read_status(agent, &output(code, stdout, stderr)), expected, "{agent} {stdout}{stderr}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_view_never_starts_the_agent_and_a_check_keeps_only_the_state() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("codex");
        let log = dir.path().join("calls");
        std::fs::write(&bin, format!("#!/bin/sh\necho \"$*\" >> '{}'\necho 'Not logged in: demo-detail' >&2\nexit 1\n", log.display())).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();

        assert_eq!(view_of("codex", &bin)["sign_in"], "not_checked");
        assert!(!log.exists(), "a page load started the agent");

        assert_eq!(sign_in("codex", &bin).await, SignIn::No);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "login status\n");
        let view = view_of("codex", &bin);
        assert_eq!(view["sign_in"], "signed_out");
        assert!(view["checked_at"].is_i64());
        assert!(!view.to_string().contains("demo-detail"));

        note(&bin, SignIn::Yes);
        assert_eq!(view_of("codex", &bin)["sign_in"], "signed_in");
    }

    #[test]
    fn antigravity_rows_become_one_model_with_its_levels() {
        let listing = "Fetching available models...\ndemo-one-high\tDemo One (High)\ndemo-one-xhigh\tDemo One (XHigh)\n\
            demo-one-medium\tDemo One (Medium)\ndemo-plain\tDemo Plain\ndemo-two-high\tDemo Two (High)\n--model\tBad\n";
        assert_eq!(agy_models(listing), [
            json!({"id":"demo-one","label":"Demo One","efforts":["medium","high","xhigh"],"default_effort":"high"}),
            json!({"id":"demo-plain","label":"Demo Plain","efforts":[],"default_effort":""}),
            json!({"id":"demo-two","label":"Demo Two","efforts":["high"],"default_effort":"high"}),
        ]);
    }

    #[test]
    fn a_missing_sign_in_names_its_agent_in_plain_words() {
        assert_eq!(signed_out_sentence(CliAgentKind::Codex, false), "Codex CLI is not signed in on this computer.");
        for kind in CliAgentKind::all() {
            for account in [false, true] {
                assert_eq!(signed_out(&signed_out_sentence(kind, account)), Some((kind.id(), account)));
            }
        }
        assert_eq!(signed_out("Codex timed out."), None);
    }
}

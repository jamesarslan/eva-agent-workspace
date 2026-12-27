//! OMP settings for one session. A person's own OMP settings can allow a tool or a command for
//! good. OMP then runs it without asking, so Eva never sees it. Eva adds a settings file for the
//! session that sends those steps to Eva again. What the person blocked in OMP stays blocked.
//!
//! OMP also reads its settings again while it runs, and the project's own file is one the agent
//! can write. So the session's file names every rule that held at the start, and a later change
//! that would need a different file stops the session.
use super::*;
use crate::model_connections::omp::{private_dir, private_file};
use eva_local::sandbox::OMP_SETTINGS_DIR;
use serde_json::Map;

const UNREADABLE: &str = "Eva could not read OMP's own settings, so it cannot make sure that OMP asks first. Run `omp config list` in the project folder, fix what it reports, then start again.";
const UNCHECKED: &str =
    "Eva could not read OMP's own settings. A tool that they allow runs without asking Eva.";
pub(super) const CHANGED: &str = "OMP's settings changed while this session was running. They decide which steps need your approval, so Eva stopped the session. Resume it to go on with the new settings.";
/// Tools that only look something up. OMP runs them without asking unless a rule says otherwise.
const LOOKUPS: &[&str] = &["read", "grep", "glob", "find", "ast_grep", "lsp", "web_search"];
/// Tools that change something, run something, or hand work to a helper.
const ACTIONS: &[&str] = &[
    "bash", "write", "edit", "ast_edit", "eval", "task", "debug", "github", "gitlab", "browser",
    "computer", "security_scan", "learn", "manage_skill", "retain", "memory_edit", "vibe_spawn",
    "vibe_send",
];

/// The session's settings file. It is removed when the session's driver stops.
pub(super) struct Overlay {
    path: PathBuf,
    settings: Value,
    /// Every lookup asks too, and a helper agent can do none of the steps that ask.
    asks_for_all: bool,
    /// Lists the person's settings without this file.
    listing: TokioCommand,
    /// The project, when the list is made beside it because the person did not trust it. The list
    /// then says nothing about the project's own files, so a change in them does not fit.
    beside: Option<PathBuf>,
    /// The files those settings come from, with what each one held when Eva read them.
    sources: Vec<(PathBuf, Option<Vec<u8>>)>,
}

impl Overlay {
    /// What a helper agent can do is settled when OMP starts, whatever the level is by now.
    pub(super) fn helper_reason(&self) -> &'static str {
        use crate::work_policy::reason::{HELPERS, HELPERS_LIMITED};
        if self.asks_for_all { HELPERS_LIMITED } else { HELPERS }
    }

    /// Whether OMP may have read its settings again: a tool ended, or a new turn starts.
    pub(super) fn due(ev: &NormalizedEvent) -> bool {
        ev.kind == "tool_end" || (ev.kind == "status" && ev.payload["state"] == "running")
    }

    /// Whether the person's settings, as OMP reads them now, still give the file it started with.
    pub(super) async fn still_fits(&mut self) -> bool {
        let (mut changed, mut unseen) = (false, false);
        for (path, held) in &mut self.sources {
            let now = std::fs::read(&*path).ok();
            let other = now != *held;
            changed |= other;
            unseen |= other && self.beside.as_ref().is_some_and(|project| path.starts_with(project));
            *held = now;
        }
        !changed || !unseen && read(&mut self.listing).await.is_some_and(|own| overlay(&own, self.asks_for_all) == self.settings)
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The settings files OMP reads for this command: two in the project and the person's own.
fn sources(command: &std::process::Command, project: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let env = |name: &str| {
        let own = command.get_envs().find(|(key, _)| *key == name).and_then(|(_, value)| value);
        own.map(PathBuf::from).or_else(|| std::env::var_os(name).map(PathBuf::from))
    };
    let person = env("PI_CODING_AGENT_DIR")
        .unwrap_or_else(|| env("HOME").unwrap_or_else(crate::config::home_dir).join(".omp/agent"));
    [project.join(".omp/config.yml"), project.join(".omp/settings.json"), person.join("config.yml")]
        .into_iter()
        .map(|path| (path.clone(), std::fs::read(path).ok()))
        .collect()
}

/// Give OMP the session's settings file, before it starts.
pub(super) async fn apply(
    live: &LiveWorkSession,
    bin: &Path,
    args: &mut Vec<String>,
    level: WorkLevel,
    account: Option<&vendor::Lease>,
) -> Result<Option<Overlay>, String> {
    let trust = live.trust_mode().clamped_to(level);
    let ask_all = matches!(trust, TrustMode::Strict | TrustMode::Ask | TrustMode::Edits);
    let listing = ["config", "list", "--json"].map(str::to_owned);
    let command = vendor::command(live, bin, &listing, level, account)?;
    let sources = sources(&command, &live.cwd);
    let beside = eva_trust::omp_beside(&live.db.data_dir(), &live.cwd)?.map(|_| live.cwd.clone());
    let mut listing = TokioCommand::from(command);
    let Some(own) = read(&mut listing).await else {
        if ask_all {
            return Err(UNREADABLE.into());
        }
        live.append_event("status", json!({"state":"warn", "text":UNCHECKED}));
        return Ok(None);
    };
    let settings = overlay(&own, ask_all);
    let dir = live.db.data_dir().join(OMP_SETTINGS_DIR);
    let path = dir.join(format!("{}.yml", live.id));
    let saved = if dir.is_dir() { Ok(()) } else { private_dir(&dir) };
    let _ = std::fs::remove_file(&path);
    // JSON is valid YAML, which is what OMP reads.
    saved
        .and_then(|()| private_file(&path, &settings.to_string()))
        .map_err(|_| "Eva could not save the settings for this session. Check the data folder permissions.")?;
    args.extend(["--config".into(), path.to_string_lossy().into_owned()]);
    Ok(Some(Overlay { path, settings, asks_for_all: ask_all, listing, beside, sources }))
}

/// The person's own settings as OMP itself merges them for this folder.
async fn read(command: &mut TokioCommand) -> Option<Value> {
    command.stdin(Stdio::null()).kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(20), command.output()).await.ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok().filter(Value::is_object)
}

fn is(value: &Value, policy: &str) -> bool {
    value.as_str().is_some_and(|s| s.trim().eq_ignore_ascii_case(policy))
}

/// What the session's file must say. A rule the file leaves out could be set by a later change to
/// the project's file, so it names every tool that acts and every rule the person has.
fn overlay(own: &Value, ask_all: bool) -> Value {
    // Without a rule of its own, OMP asks for every tool that changes or runs something.
    let answer = if ask_all { json!("prompt") } else { Value::Null };
    let lookups = LOOKUPS.iter().filter(|_| ask_all);
    let mut approval: Map<String, Value> =
        lookups.chain(ACTIONS).map(|name| ((*name).to_string(), answer.clone())).collect();
    for (name, rule) in own["tools.approval"]["value"].as_object().into_iter().flatten() {
        if is(rule, "deny") || is(rule, "prompt") {
            approval.insert(name.clone(), rule.clone());
        } else if is(rule, "allow") && (ask_all || !LOOKUPS.contains(&name.as_str())) {
            approval.insert(name.clone(), answer.clone());
        }
    }
    json!({
        "tools": {"approval": approval},
        "bash": {"patterns": commands(&own["bash.patterns"]["value"], ask_all)},
    })
}

/// The person's command rules, with a question in place of each rule that lets a command run.
fn commands(own: &Value, ask_all: bool) -> Vec<Value> {
    let own = own.as_array().map(Vec::as_slice).unwrap_or_default();
    let allows = |rule: &Value| is(&rule["approval"], "allow");
    // OMP puts a list before the ones in its own files, and the first match wins. An empty list
    // clears all of them, so it is used when no rule asks or blocks.
    if own.iter().all(allows) {
        return Vec::new();
    }
    let mut rules: Vec<Value> = own.to_vec();
    for rule in rules.iter_mut().filter(|rule| allows(rule)) {
        rule["approval"] = json!("prompt");
    }
    // The last rule keeps later ones from counting. In Smart it would also stop helper agents,
    // which cannot answer a question, from running any command.
    if ask_all {
        rules.push(json!({"match": "*", "approval": "prompt"}));
    }
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(approval: Value, patterns: Value) -> Value {
        json!({"tools.approval":{"value":approval}, "bash.patterns":{"value":patterns}})
    }

    #[test]
    fn asking_modes_ask_for_every_step_and_keep_what_the_person_blocked() {
        let mine = own(json!({"bash":" Allow ", "read":"allow", "write":"deny", "mcp__a__b":"allow"}), json!([]));
        let made = overlay(&mine, true);
        let approval = &made["tools"]["approval"];
        for name in ["bash", "read", "edit", "task", "web_search", "mcp__a__b"] {
            assert_eq!(approval[name], "prompt", "{name}");
        }
        assert_eq!(approval["write"], "deny");
        assert_eq!(made["bash"]["patterns"], json!([]));
        assert_eq!(overlay(&json!({}), true)["tools"]["approval"]["bash"], "prompt");
    }

    #[test]
    fn smart_names_every_tool_that_acts_so_a_later_project_rule_cannot_allow_it() {
        let made = overlay(&json!({}), false);
        for name in ACTIONS {
            assert_eq!(made["tools"]["approval"].get(*name), Some(&Value::Null), "{name}");
        }
        for name in LOOKUPS {
            assert_eq!(made["tools"]["approval"].get(*name), None, "{name}");
        }
        assert_eq!(made["bash"]["patterns"], json!([]));

        let mine = json!({"bash":"prompt", "read":"allow", "write":"deny", "edit":"allow", "mcp__a__b":"allow"});
        let approval = overlay(&own(mine, json!([])), false)["tools"]["approval"].clone();
        assert_eq!((&approval["bash"], &approval["write"]), (&json!("prompt"), &json!("deny")));
        assert_eq!((approval.get("edit"), approval.get("mcp__a__b")), (Some(&Value::Null), Some(&Value::Null)));
        assert_eq!(approval.get("read"), None);
    }

    #[test]
    fn command_rules_that_allow_are_asked_and_the_others_stay_in_order() {
        let rule = |text: &str, approval: &str| json!({"match":text, "approval":approval});
        let made = |rules: Value, ask_all| overlay(&own(json!({}), rules), ask_all)["bash"]["patterns"].clone();
        assert_eq!(made(json!([rule("git *", "allow")]), false), json!([]));
        let mine = json!([rule("git status", "allow"), rule("git *", "deny")]);
        let asked = json!([rule("git status", "prompt"), rule("git *", "deny")]);
        assert_eq!(made(mine.clone(), false), asked);
        assert_eq!(
            made(mine, true),
            json!([rule("git status", "prompt"), rule("git *", "deny"), rule("*", "prompt")])
        );
    }

    /// A stand-in for `omp config list --json` that prints a file.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_later_rule_that_lets_a_step_run_unasked_no_longer_fits() {
        let dir = std::env::temp_dir().join(format!("eva-omp-settings-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join(".omp")).unwrap();
        let file = dir.join(".omp/config.yml");
        let save = |settings: Value| std::fs::write(&file, settings.to_string()).unwrap();
        let start = own(json!({}), json!([{"match":"git push *", "approval":"prompt"}]));
        save(start.clone());
        let mut listing = std::process::Command::new("cat");
        listing.arg(&file);
        let mut made = Overlay {
            path: dir.join("session.yml"),
            settings: overlay(&start, false),
            asks_for_all: false,
            sources: sources(&listing, &dir),
            listing: TokioCommand::from(listing),
            beside: None,
        };
        assert!(made.still_fits().await);
        // A change that leaves the rules alone, and one that allows what the file already names.
        let mut other = start.clone();
        other["theme"] = json!({"value":"dark"});
        save(other);
        assert!(made.still_fits().await);
        let mut pinned = start.clone();
        pinned["tools.approval"]["value"] = json!({"bash":"allow"});
        save(pinned);
        assert!(made.still_fits().await);
        for rules in [
            own(json!({"mcp__site__post":"allow"}), start["bash.patterns"]["value"].clone()),
            own(json!({}), json!([{"match":"git push *", "approval":"prompt"}, {"match":"touch *", "approval":"allow"}])),
            own(json!({}), json!([])),
        ] {
            save(rules.clone());
            assert!(!made.still_fits().await, "{rules}");
            save(start.clone());
            assert!(made.still_fits().await);
        }
        // Made beside a folder without a yes, the list cannot say what the project's file changed.
        save(start.clone());
        assert!(made.still_fits().await);
        made.beside = Some(dir.clone());
        save(json!({"theme":{"value":"light"}}));
        assert!(!made.still_fits().await);
        (made.beside, _) = (None, save(start.clone()));
        assert!(made.still_fits().await);
        std::fs::write(&file, "not settings").unwrap();
        assert!(!made.still_fits().await);

        use crate::work_policy::reason::{HELPERS, HELPERS_LIMITED};
        assert_eq!(made.helper_reason(), HELPERS);
        made.asks_for_all = true;
        assert_eq!(made.helper_reason(), HELPERS_LIMITED);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

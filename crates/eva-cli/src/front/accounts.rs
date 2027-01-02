//! The accounts with a key that a person saved in Models, or with /login while Eva ran. Eva keeps
//! them in her data; a chat in a folder only reads them, so that the same key is not asked for twice.

use crate::{ConfiguredLane, LaneReach};
use eva_doctor::{LaneKeySource, LaneKeySpec};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What Eva writes down about an account, as far as a chat in a folder needs it.
#[derive(Clone, Deserialize)]
struct Account {
    id: String,
    label: String,
    provider: String,
    base_url: String,
    model: String,
    #[serde(default)]
    reasoning_effort: String,
    #[serde(default)]
    vault_slot: String,
    #[serde(default)]
    keyless: bool,
    #[serde(default = "yes")]
    enabled: bool,
}

/// Another model of an account.
#[derive(Deserialize)]
struct Model {
    id: String,
    account_id: String,
    label: String,
    model: String,
    #[serde(default)]
    reasoning_effort: String,
}

fn yes() -> bool {
    true
}

/// Empty when there is none or Eva's data cannot be read now. No key is opened.
pub(crate) fn saved(data: &Path) -> Vec<ConfiguredLane> {
    saved_and_ids(data).0
}

/// Presets must not use a file lane which mirrors a saved account or
/// which the owner switched off in the running Eva.
pub(crate) fn saved_and_ids(data: &Path) -> (Vec<ConfiguredLane>, Option<std::collections::BTreeSet<String>>) {
    #[derive(Deserialize)]
    struct SavedId { id: String }
    let file = data.join("eva.db");
    if matches!(file.try_exists(), Ok(false)) {
        return (Vec::new(), Some(Default::default()));
    }
    let read = |name| setting(&file, name).ok().map(|value| value.unwrap_or_else(|| "[]".into()));
    let providers = read("model_router.providers").unwrap_or_default();
    let models = read("model_router.models").unwrap_or_default();
    // A missing database is normal for a standalone terminal. An unreadable
    // registry cannot prove that a preset is free of conflicting accounts.
    let ids = [&providers, &models].into_iter()
        .map(|text| serde_json::from_str::<Vec<SavedId>>(text).ok())
        .collect::<Option<Vec<_>>>()
        .and_then(|rows| {
            let order = setting(&file, "models.order").ok()?
                .map(|raw| serde_json::from_str::<crate::google_signin::DbModelChoices>(&raw))
                .transpose().ok()?.unwrap_or_default();
            Some(rows.into_iter().flatten().map(|record| record.id).chain(order.off).collect())
        });
    let accounts: Vec<Account> = serde_json::from_str(&providers).unwrap_or_default();
    let more: Vec<Model> = serde_json::from_str(&models).unwrap_or_default();
    let more = more.into_iter().filter_map(|model| {
        let account = accounts.iter().find(|account| account.id == model.account_id)?.clone();
        Some(Account { id: model.id, label: model.label, model: model.model, reasoning_effort: model.reasoning_effort, ..account })
    });
    (accounts.iter().cloned().chain(more).filter_map(lane).collect(), ids)
}

/// The ChatGPT accounts that Eva keeps apart from the usual one, each in a folder of its own: their
/// ID and the name that the person gave them.
pub(crate) fn plans(data: &Path) -> Vec<(String, String)> {
    let read = || -> rusqlite::Result<Vec<(String, String)>> {
        let con = Connection::open_with_flags(data.join("eva.db"), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        con.busy_timeout(Duration::from_millis(500))?;
        let mut rows = con.prepare("SELECT id, label FROM agent_profiles WHERE agent = 'codex' AND state = 'ready' AND existing = 0 ORDER BY label COLLATE NOCASE")?;
        let found = rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect();
        found
    };
    read().unwrap_or_default().into_iter().filter(|(id, _)| home_of(data, id).is_some()).collect()
}

/// The ChatGPT accounts that Eva is signed in to herself and whose plan she may use: what
/// `--account` calls them, and their name.
pub(crate) fn own_plans(data: &Path) -> Vec<(String, String)> {
    eva_turns::plan::ready(data).into_iter().map(|one| (eva_turns::plan::name(&one.id), eva_tui::clean(&one.label))).collect()
}

/// What to do when the plan or limit of the current account `now` is used up and other signed-in
/// accounts or models are ready.
pub(crate) fn other_plan(data: &Path, now: &str) -> Option<String> {
    if let Some((_, label)) = plans(data).into_iter().find(|(id, _)| id != now) {
        return Some(format!("Your account {label} is another plan: /model {label} goes on with it."));
    }
    let mut alternatives = Vec::new();
    for (id, label) in own_plans(data) {
        if id != now && !label.is_empty() {
            alternatives.push(label);
        }
    }
    for lane in saved(data) {
        if lane.id != now && !lane.label.is_empty() && !alternatives.iter().any(|a| a == &lane.label) {
            alternatives.push(lane.label);
        }
    }
    let mut seen_programs: Vec<String> = Vec::new();
    for offer in super::programs::cached_offers(data) {
        if offer.chosen.program == now || seen_programs.contains(&offer.chosen.program) {
            continue;
        }
        let label = offer.chosen.words();
        if !label.is_empty() && !alternatives.iter().any(|a| a == &label) {
            seen_programs.push(offer.chosen.program);
            alternatives.push(label);
        }
    }
    if alternatives.is_empty() {
        return None;
    }
    let first = &alternatives[0];
    if alternatives.len() == 1 {
        Some(format!("Another signed-in model is ready ({first}): /model {first} goes on with it."))
    } else {
        let shown: Vec<&str> = alternatives.iter().take(3).map(String::as_str).collect();
        Some(format!("Other signed-in models are ready ({}): /model {first} goes on with it.", shown.join(", ")))
    }
}

/// The folder where Codex keeps the sign-in of such an account.
pub(crate) fn home_of(data: &Path, id: &str) -> Option<PathBuf> {
    eva_plugins::profiles::profile_dir(data, id, false).ok()
}

fn setting(database: &Path, name: &str) -> rusqlite::Result<Option<String>> {
    let con = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    con.busy_timeout(Duration::from_millis(500))?;
    con.query_row("SELECT value FROM settings WHERE key = ?1", [name], |row| row.get(0)).optional()
}

fn lane(account: Account) -> Option<ConfiguredLane> {
    let Account { id, label, provider, base_url, model, reasoning_effort, vault_slot, keyless, enabled } = account;
    if !enabled || !matches!(provider.as_str(), "openrouter" | "openai_compat") || base_url.is_empty() || model.is_empty() {
        return None;
    }
    let source = match vault_slot.strip_prefix("env:") {
        Some(variable) => LaneKeySource::EnvVar(variable.into()),
        None => LaneKeySource::Vault(vault_slot),
    };
    let key_spec = (!keyless).then(|| LaneKeySpec { lane_id: id.clone(), label: label.clone(), source });
    let thinking_level = if reasoning_effort == "auto" { String::new() } else { reasoning_effort };
    // The rows of a chat in a folder are called after their model.
    let reach = LaneReach { base_url, model, thinking_level, ..LaneReach::default() };
    Some(ConfiguredLane { label: id.clone(), id, kind: "openai".into(), key_spec, reach })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn save(data: &Path, accounts: serde_json::Value, models: serde_json::Value) {
        let con = Connection::open(data.join("eva.db")).unwrap();
        con.execute_batch("CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);").unwrap();
        for (key, value) in [("model_router.providers", accounts), ("model_router.models", models)] {
            con.execute("INSERT OR REPLACE INTO settings VALUES (?1, ?2)", [key, &value.to_string()]).unwrap();
        }
    }

    /// A ChatGPT account that Eva keeps apart, with its folder.
    pub(crate) fn save_plan(data: &Path, id: &str, label: &str, state: &str) {
        let con = Connection::open(data.join("eva.db")).unwrap();
        con.execute_batch("CREATE TABLE IF NOT EXISTS agent_profiles (id TEXT PRIMARY KEY, label TEXT, agent TEXT, state TEXT, existing INTEGER NOT NULL DEFAULT 0);").unwrap();
        con.execute("INSERT INTO agent_profiles (id, label, agent, state) VALUES (?1, ?2, 'codex', ?3)", [id, label, state]).unwrap();
        eva_plugins::profiles::profile_dir(data, id, true).unwrap();
    }

    #[test]
    fn a_plan_that_eva_keeps_apart_has_its_name_and_its_folder() {
        let data = tempfile::tempdir().unwrap();
        assert!(plans(data.path()).is_empty());
        let (ready, saved) = ("vp_0123456789abcdef0123456789abcdef", "vp_1123456789abcdef0123456789abcdef");
        save_plan(data.path(), ready, "Personal", "ready");
        save_plan(data.path(), saved, "Studio", "saved");
        assert_eq!(plans(data.path()), [(ready.to_string(), "Personal".to_string())]);
        assert!(home_of(data.path(), ready).is_some_and(|home| home.ends_with(ready)) && home_of(data.path(), "../x").is_none());
    }

    #[test]
    fn a_plan_at_its_limit_names_the_other_plan() {
        let data = tempfile::tempdir().unwrap();
        let (one, two) = ("vp_0123456789abcdef0123456789abcdef", "vp_1123456789abcdef0123456789abcdef");
        assert_eq!(other_plan(data.path(), ""), None);
        save_plan(data.path(), one, "Personal", "ready");
        assert_eq!(other_plan(data.path(), "").as_deref(), Some("Your account Personal is another plan: /model Personal goes on with it."));
        assert_eq!(other_plan(data.path(), one), None, "the one that is used up is no way out");
        save_plan(data.path(), two, "Studio", "ready");
        assert!(other_plan(data.path(), one).unwrap().contains("/model Studio"));
    }

    #[test]
    fn plan_limit_offers_other_signed_in_models_by_name() {
        let data = tempfile::tempdir().unwrap();
        save(
            data.path(),
            json!([{"id": "openrouter-main", "label": "OpenRouter", "provider": "openrouter", "base_url": "https://openrouter.ai/api/v1", "model": "demo-large", "vault_slot": "lane:openrouter-main"}]),
            json!([]),
        );
        let msg = other_plan(data.path(), "claude").unwrap();
        assert!(msg.contains("/model openrouter-main"), "{msg}");
    }

    #[test]
    fn an_account_of_models_is_a_model_here_too() {
        let data = tempfile::tempdir().unwrap();
        assert!(saved(data.path()).is_empty() && !data.path().join("eva.db").exists(), "looking makes no file");
        let account = |id: &str, provider: &str, slot: &str| json!({"id": id, "label": "Personal", "provider": provider, "base_url": "https://api.example.com/v1", "model": "demo-large", "vault_slot": slot, "reasoning_effort": "auto"});
        save(
            data.path(),
            json!([account("one", "openrouter", "lane:one"), account("two", "openai_compat", "env:DEMO_KEY"), account("own", "eva_local", "")]),
            json!([{"id": "more", "account_id": "one", "label": "Small", "model": "demo-small", "reasoning_effort": "low"}, {"id": "lost", "account_id": "gone", "label": "", "model": "demo"}]),
        );
        let found = saved(data.path());
        let rows: Vec<_> = found.iter().map(|lane| (lane.id.as_str(), lane.reach.model.as_str(), lane.reach.thinking_level.as_str())).collect();
        assert_eq!(rows, [("one", "demo-large", ""), ("two", "demo-large", ""), ("more", "demo-small", "low")]);
        assert_eq!(found[2].key_spec.as_ref().unwrap().source, LaneKeySource::Vault("lane:one".into()));
        assert_eq!(found[1].key_spec.as_ref().unwrap().source, LaneKeySource::EnvVar("DEMO_KEY".into()));
        std::fs::write(data.path().join("eva.db"), "no database").unwrap();
        assert!(saved(data.path()).is_empty());
    }
}

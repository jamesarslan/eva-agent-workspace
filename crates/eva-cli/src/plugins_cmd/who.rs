//! `eva plugins who`: the agents that may use an app. The running Eva saves the choice, because agents
//! with a list of apps of their own get it there too.

use std::io;
use std::process::ExitCode;

use eva_plugins::{AccountView, OnlyFor, PluginStore, Vault};
use serde_json::{json, Value};

use crate::chat::api::{encode, text, ChatApi};
use crate::chat::talk::{agents, find_agent, named, Agent};
use crate::{emit_error, out_line, print_json};

const FOR_A_PERSON: &str = "Only you can choose who may use an app. Run this in your own terminal.";

pub(super) fn run<V: Vault>(store: &PluginStore<V>, account: &str, chosen: &[String], all: bool, json: bool) -> io::Result<ExitCode> {
    if (all || !chosen.is_empty()) && crate::asking_off::started_by_eva() {
        return emit_error(FOR_A_PERSON, json, 2);
    }
    let answer = crate::chat::daemon::connect()
        .map_err(|e| e.user_message())
        .and_then(|eva| perform(eva.as_ref(), store, account, chosen, all));
    match answer {
        Err(why) => emit_error(&why, json, 1),
        Ok((value, _)) if json => print_json(&value),
        Ok((_, lines)) => {
            for line in lines {
                out_line(&line)?;
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn perform<V: Vault>(eva: &dyn ChatApi, store: &PluginStore<V>, account: &str, chosen: &[String], all: bool) -> Result<(Value, Vec<String>), String> {
    let known = agents(eva).map_err(|e| e.message)?;
    let before = super::find_account_any(store, account)?;
    let path = format!("/api/local/plugins/{}/who", encode(&before.id));
    let now = eva.get(&path).map_err(|e| e.message)?;
    // Agents whose own settings allow no app at all.
    let closed: Vec<&str> = now["agents"].as_array().into_iter().flatten().filter(|a| a["can_use"] == false).map(|a| text(a, "id")).collect();
    let mut lines = Vec::new();
    if all || !chosen.is_empty() {
        let mut ids = Vec::new();
        for name in chosen {
            let agent = find_agent(&known, name)?;
            if closed.contains(&agent.id.as_str()) {
                return Err(format!("The settings of {} allow no apps. Change that in Agents first.", agent.name));
            }
            ids.push(agent.id.clone());
        }
        let who = if all { json!("everyone") } else { json!({ "agents": ids }) };
        eva.post(&path, &json!({ "who": who })).map_err(|e| e.message)?;
        if !all && !super::enabled_harnesses_of(&before).is_empty() {
            lines.push("Projects and other programs no longer get it.".to_string());
        }
    }
    let account = store.account(&before.id).map_err(|e| e.to_string())?;
    lines.insert(0, words(&account, &known));
    if account.enabled.only_for.is_none() && !closed.is_empty() {
        let names: Vec<&str> = known.iter().filter(|a| a.enabled && closed.contains(&a.id.as_str())).map(|a| a.name.as_str()).collect();
        lines.push(format!("Without {}: their settings allow no apps.", names.join(", ")));
    }
    let mut value = json!({ "account": account.name, "id": account.id, "on": is_on(&account), "without": closed });
    value["who"] = account.enabled.only_for.as_ref().map_or(json!("everyone"), |only| json!(only));
    Ok((value, lines))
}

fn is_on(account: &AccountView) -> bool {
    !account.enabled.paused && account.enabled.eva != Some(false)
}

fn words(account: &AccountView, known: &[Agent]) -> String {
    let app = format!("{} ({})", account.name, account.service_label);
    let name = |id: &String| named(known, id).map_or(id.clone(), |a| a.name.clone());
    match &account.enabled.only_for {
        _ if account.enabled.paused => format!("{app} is turned off, so no agent may use it."),
        _ if account.enabled.eva == Some(false) => format!("No agent may use {app} yet."),
        None => format!("Every agent whose settings allow it may use {app}."),
        Some(OnlyFor::Agents(ids)) if ids.is_empty() => format!("No agent may use {app}."),
        Some(OnlyFor::Agents(ids)) => format!("Only {} may use {app}.", ids.iter().map(name).collect::<Vec<_>>().join(", ")),
        Some(OnlyFor::Chat { agent, .. }) => format!("Only one chat with {} may use {app}.", name(agent)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::api::{Refusal, Stream};
    use eva_plugins::{Harness, MemoryVault};
    use std::collections::BTreeMap;

    /// An Eva with three agents. Planner's own settings allow no apps.
    struct Fake<'a>(&'a PluginStore<MemoryVault>);

    impl ChatApi for Fake<'_> {
        fn base_url(&self) -> String {
            String::new()
        }
        fn send(&self, method: &str, path: &str, _: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), Refusal> {
            let agent = |id: &str, name: &str| json!({ "id": id, "name": name, "enabled": true, "can_use": id != "planner" });
            let all = [agent("eva", "Eva"), agent("agent-reader", "Reader"), agent("planner", "Planner")];
            if path == "/api/agents" {
                return Ok((200, json!({ "dots": all })));
            }
            let id = path.strip_prefix("/api/local/plugins/").and_then(|p| p.strip_suffix("/who")).unwrap();
            if method == "POST" {
                let only = match &body.unwrap()["who"] {
                    Value::String(everyone) if everyone == "everyone" => None,
                    who => Some(serde_json::from_value(who.clone()).unwrap()),
                };
                self.0.share_connection(id, only).unwrap();
            }
            Ok((200, json!({ "agents": all })))
        }
        fn stream(&self, _: &str, _: &[(&str, &str)], _: &Value) -> Result<Stream, Refusal> {
            unreachable!()
        }
    }

    #[test]
    fn an_app_is_given_to_some_agents_and_to_all_again() {
        let home = tempfile::tempdir().unwrap();
        let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
        let id = store.save_unassigned_account("playwright", "Work", &BTreeMap::new(), &BTreeMap::new()).unwrap().id;
        let who = |chosen: &[&str], all: bool| {
            let chosen: Vec<String> = chosen.iter().map(|name| name.to_string()).collect();
            perform(&Fake(&store), &store, "work", &chosen, all).map(|(value, lines)| (value, lines.join(" ")))
        };
        assert!(who(&[], true).unwrap().1.contains("Every agent whose settings allow it may use"));
        store.set_harness_enabled(&id, Harness::Claude, true).unwrap();
        let (value, said) = who(&["reader"], false).unwrap();
        assert!(said.starts_with("Only Reader may use ") && said.contains("Projects and other programs no longer get it."), "{said}");
        assert_eq!(value["who"], json!({ "agents": ["agent-reader"] }));
        assert_eq!(who(&[], false).unwrap().0, value, "asking changes nothing");
        assert!(who(&["Eva", "Planner"], false).unwrap_err().contains("The settings of Planner allow no apps"));
        assert!(who(&["Nobody"], false).unwrap_err().contains("There is no agent called"));
        assert_eq!(who(&[], false).unwrap().0, value, "a wrong name changes nothing");
        let (value, said) = who(&[], true).unwrap();
        assert!(value["who"] == "everyone" && said.contains("Without Planner: their settings allow no apps."), "{said}");
        store.set_only_for(&id, Some(OnlyFor::Chat { agent: "eva".into(), thread: "t".into() })).unwrap();
        assert!(who(&[], false).unwrap().1.starts_with("Only one chat with Eva may use "));
        store.set_paused(&id, true).unwrap();
        assert!(who(&[], false).unwrap().1.contains("is turned off"));
    }
}

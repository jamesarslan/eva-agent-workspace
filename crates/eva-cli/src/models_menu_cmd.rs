//! The models of the accounts, as the menu in Chat and Work offers them: `eva models menu`, `on`,
//! `off`, `add`, `refresh` and `use`. The running Eva keeps the choices, so every window agrees.

use std::io;
use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use serde_json::{json, Value};

use crate::daemon_client::{DaemonClient, DaemonError};
use crate::{emit_error, out_line, print_json};

const MENU: &str = "/api/local/model-menu";
/// Models that one line of an unclear name lists.
const NAMED: usize = 8;

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Place {
    /// New chats.
    Chat,
    /// New Work sessions.
    Work,
    /// Both.
    All,
}

#[derive(Subcommand)]
pub(crate) enum MenuAction {
    /// Show the models of your accounts that Chat and Work offer.
    Menu {
        /// Only models and accounts with these words.
        search: Vec<String>,

        /// Also show the models that are switched off.
        #[arg(long)]
        all: bool,
    },

    /// Bring models back into the menu of Chat and Work.
    On {
        /// The model's ID or name, as `eva models menu --all` shows it.
        #[arg(required = true)]
        models: Vec<String>,

        /// The account, when several offer the model.
        #[arg(long)]
        account: Option<String>,
    },

    /// Leave models out of the menu. Chats that use one keep it.
    Off {
        /// The model's ID or name, as `eva models menu` shows it.
        #[arg(required = true)]
        models: Vec<String>,

        /// The account, when several offer the model.
        #[arg(long)]
        account: Option<String>,
    },

    /// Add a model that an account does not list, by its ID.
    Add {
        /// The account's name or ID, as `eva models menu` shows it.
        account: String,

        /// The model's ID, as the provider writes it.
        model: String,

        /// Send one small request first, and add the model only when it answers.
        #[arg(long)]
        check: bool,
    },

    /// Ask the providers now which models they have.
    Refresh {
        /// Only this account.
        account: Option<String>,
    },

    /// Start new chats, new Work sessions or both with a model.
    Use {
        /// The model's ID or name.
        model: String,

        /// The account, when several offer the model.
        #[arg(long)]
        account: Option<String>,

        /// How hard the model thinks, for example low or high.
        #[arg(long)]
        effort: Option<String>,

        /// What the model is for.
        #[arg(long = "for", value_enum, default_value = "all")]
        place: Place,
    },
}

/// The part of the running Eva that the commands need.
trait Menu {
    fn read(&self, query: &[(&str, &str)]) -> Result<Value, DaemonError>;
    fn change(&self, body: &Value) -> Result<Value, DaemonError>;
}

impl Menu for DaemonClient {
    fn read(&self, query: &[(&str, &str)]) -> Result<Value, DaemonError> {
        let query: Vec<String> = query.iter().map(|(k, v)| format!("{k}={}", encoded(v))).collect();
        self.get_json(&if query.is_empty() { MENU.into() } else { format!("{MENU}?{}", query.join("&")) })
    }

    fn change(&self, body: &Value) -> Result<Value, DaemonError> {
        // A refresh and a check wait for a provider, so they have no read limit of their own.
        match self.stream_here(MENU, &[], body)? {
            Ok(answer) => serde_json::from_reader(answer).map_err(|e| DaemonError::InvalidJson(format!("Eva's answer was not readable: {e}"))),
            Err((status, body)) => Err(DaemonError::HttpStatus { status, message: text(&body["error"]).to_owned() }),
        }
    }
}

fn encoded(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") })
        .collect()
}

pub(crate) fn run(action: MenuAction, json: bool) -> io::Result<ExitCode> {
    let answer = DaemonClient::connect_local().map_err(|e| e.user_message()).and_then(|eva| perform(&eva, action));
    match answer {
        Err(message) => emit_error(&message, json, 1),
        Ok((value, _)) if json => print_json(&value),
        Ok((_, lines)) => {
            for line in lines {
                out_line(&line)?;
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

type Answer = Result<(Value, Vec<String>), String>;

fn perform(eva: &impl Menu, action: MenuAction) -> Answer {
    let said = |e: DaemonError| e.user_message();
    match action {
        MenuAction::Menu { search, all } => {
            let words = search.join(" ").to_lowercase();
            let mut view = eva.read(&[]).map_err(said)?;
            if all {
                for account in list_mut(&mut view["accounts"]) {
                    *account = whole(eva, account)?;
                }
            }
            for account in list_mut(&mut view["accounts"]) {
                let name = text(&account["name"]).to_lowercase();
                list_mut(&mut account["models"]).retain(|m| {
                    let row = format!("{name} {} {}", text(&m["id"]), text(&m["name"])).to_lowercase();
                    words.split_whitespace().all(|w| row.contains(w))
                });
            }
            let lines = menu_lines(&view, words.is_empty());
            Ok((view, lines))
        }
        MenuAction::On { models, account } => switch(eva, &models, account.as_deref(), true),
        MenuAction::Off { models, account } => switch(eva, &models, account.as_deref(), false),
        MenuAction::Add { account, model, check } => {
            let view = eva.read(&[]).map_err(said)?;
            let account = account_of(&view, &account)?;
            if check {
                let answer = eva.change(&json!({"action": "check", "account": account["id"], "model": model})).map_err(said)?;
                if answer["works"] != true {
                    return Err(format!("{model} was not added. {}", text(&answer["problem"])).trim().to_owned());
                }
            }
            let answer = eva.change(&json!({"action": "add", "account": account["id"], "model": model})).map_err(said)?;
            Ok((answer, vec![format!("{model} is in the menu now, under {}.", text(&account["name"]))]))
        }
        MenuAction::Refresh { account } => {
            let mut body = json!({"action": "refresh"});
            if let Some(name) = &account {
                body["account"] = account_of(&eva.read(&[]).map_err(said)?, name)?["id"].clone();
            }
            let view = eva.change(&body).map_err(said)?;
            let mut lines: Vec<String> = list(&view["accounts"]).iter()
                .filter(|a| account.is_none() || a["id"] == body["account"])
                .map(|a| match text(&a["problem"]) {
                    "" => format!("{}: {} of {} models on", text(&a["name"]), a["on"], a["total"]),
                    problem => format!("{}: {problem}", text(&a["name"])),
                })
                .collect();
            if lines.is_empty() {
                lines.push("No account is connected yet.".into());
            }
            Ok((view, lines))
        }
        MenuAction::Use { model, account, effort, place } => {
            let (account, row) = find(eva, &model, account.as_deref())?;
            let effort = effort.unwrap_or_default();
            let place = match place { Place::Chat => "chat", Place::Work => "work", Place::All => "all" };
            let answer = eva
                .change(&json!({"action": "default", "place": place, "account": account["id"], "model": row["id"], "effort": effort}))
                .map_err(said)?;
            let what = match place { "chat" => "New chats start", "work" => "New Work sessions start", _ => "New chats and Work sessions start" };
            let level = if effort.is_empty() { String::new() } else { format!(", {effort} effort") };
            Ok((answer, vec![format!("{what} with {} ({}{level}).", name_of(&row), text(&account["name"]))]))
        }
    }
}

fn switch(eva: &impl Menu, models: &[String], account: Option<&str>, on: bool) -> Answer {
    let mut lines = Vec::new();
    let mut answer = Value::Null;
    // Find all of them first, so that a wrong name changes nothing.
    let found = models.iter().map(|m| find(eva, m, account)).collect::<Result<Vec<_>, _>>()?;
    for (account, row) in found {
        answer = eva
            .change(&json!({"action": "show", "account": account["id"], "models": [row["id"]], "on": on}))
            .map_err(|e| e.user_message())?;
        lines.push(format!("{} ({}) is {} the menu.", name_of(&row), text(&account["name"]), if on { "in" } else { "out of" }));
    }
    Ok((answer, lines))
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn list_mut(value: &mut Value) -> &mut Vec<Value> {
    if !value.is_array() {
        *value = json!([]);
    }
    value.as_array_mut().expect("set to a list above")
}

fn name_of(row: &Value) -> &str {
    [&row["name"], &row["model"], &row["id"]].into_iter().map(text).find(|t| !t.is_empty()).unwrap_or("The model")
}

/// An account with every model it has. The menu itself holds only those that are on.
fn whole(eva: &impl Menu, account: &Value) -> Result<Value, String> {
    let view = eva.read(&[("account", text(&account["id"]))]).map_err(|e| e.user_message())?;
    Ok(list(&view["accounts"]).first().cloned().unwrap_or_else(|| account.clone()))
}

fn account_of(view: &Value, asked: &str) -> Result<Value, String> {
    let accounts = list(&view["accounts"]);
    let same = |a: &&Value| text(&a["id"]) == asked || text(&a["name"]).eq_ignore_ascii_case(asked);
    let mut found = accounts.iter().filter(same);
    match (found.next(), found.next()) {
        (Some(account), None) => Ok(account.clone()),
        (Some(_), Some(_)) => Err(format!("Several accounts are called {asked}. Use the ID: {}.", ids(accounts))),
        _ => Err(format!("No account is called {asked}. Your accounts: {}.", ids(accounts))),
    }
}

fn ids(accounts: &[Value]) -> String {
    if accounts.is_empty() {
        return "none yet".into();
    }
    accounts.iter().map(|a| format!("{} ({})", text(&a["name"]), text(&a["id"]))).collect::<Vec<_>>().join(", ")
}

/// The model that Eva Native uses itself, as routines save it: `lane:<id>`.
pub(crate) fn own_model(eva: &DaemonClient, asked: &str) -> Result<String, String> {
    find_own(eva, asked)
}

fn find_own(eva: &impl Menu, asked: &str) -> Result<String, String> {
    let view = eva.read(&[]).map_err(|e| e.user_message())?;
    let (own, others): (Vec<Value>, Vec<Value>) = list(&view["accounts"]).iter().cloned().partition(|a| a["engine"] == "harness");
    let found = matching(eva, own, asked)?;
    if let (true, Some((account, row))) = (found.is_empty(), matching(eva, others, asked)?.first()) {
        return Err(format!("{} runs in {}. A routine needs a model that runs in Eva Native.", name_of(row), text(&account["engine_label"])));
    }
    let (_, row) = one(found, asked)?;
    match text(&row["work"]["preset"]) {
        preset if preset.starts_with("lane:") => Ok(preset.into()),
        _ => Err(format!("{} cannot answer a routine. Choose another model of Eva Native.", name_of(&row))),
    }
}

/// The one model with this ID or name. An exact ID wins over a part of a name.
fn find(eva: &impl Menu, asked: &str, account: Option<&str>) -> Result<(Value, Value), String> {
    let view = eva.read(&[]).map_err(|e| e.user_message())?;
    let wanted = match account {
        Some(name) => vec![account_of(&view, name)?],
        None => list(&view["accounts"]).to_vec(),
    };
    one(matching(eva, wanted, asked)?, asked)
}

/// The models of these accounts with this ID or name, or else with this in their name.
fn matching(eva: &impl Menu, wanted: Vec<Value>, asked: &str) -> Result<Vec<(Value, Value)>, String> {
    let mut all = Vec::new();
    for account in &wanted {
        let account = whole(eva, account)?;
        all.extend(list(&account["models"]).iter().filter(|m| m["id"] != "").map(|m| (account.clone(), m.clone())));
    }
    let asked_low = asked.to_lowercase();
    let exact = |m: &Value| text(&m["id"]) == asked || text(&m["model"]) == asked || text(&m["name"]).to_lowercase() == asked_low;
    let part = |m: &Value| format!("{} {}", text(&m["id"]), text(&m["name"])).to_lowercase().contains(&asked_low);
    if all.iter().any(|(_, m)| exact(m)) {
        all.retain(|(_, m)| exact(m));
    } else {
        all.retain(|(_, m)| part(m));
    }
    Ok(all)
}

fn one(found: Vec<(Value, Value)>, asked: &str) -> Result<(Value, Value), String> {
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(format!("No account offers {asked}. Look with: eva models menu --all, or add it with: eva models add ACCOUNT {asked}")),
        many => {
            let mut names: Vec<String> = many.iter().take(NAMED).map(|(a, m)| format!("{} ({})", text(&m["id"]), text(&a["name"]))).collect();
            if many.len() > NAMED {
                names.push(format!("and {} more", many.len() - NAMED));
            }
            Err(format!("Several models fit {asked}: {}. Use the full ID, and --account when two accounts have it.", names.join(", ")))
        }
    }
}

fn menu_lines(view: &Value, with_empty: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for account in list(&view["accounts"]) {
        let models: Vec<&Value> = list(&account["models"]).iter().filter(|m| m["id"] != "").collect();
        if models.is_empty() && !with_empty {
            continue;
        }
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(format!("{} ({} of {} on, runs in {})", text(&account["name"]), account["on"], account["total"], text(&account["engine_label"])));
        if account["state"] == "sign_in" {
            lines.push(format!("  {}", text(&account["detail"])));
        } else if models.is_empty() {
            lines.push("  No models yet. Ask the provider with: eva models refresh".into());
        }
        for row in models {
            let efforts: Vec<&str> = list(&row["efforts"]).iter().map(text).collect();
            let mut facts = Vec::new();
            for (place, name) in [("chat", "default for chats"), ("work", "default for Work")] {
                let now = &view["current"][place];
                if now["account"] == account["id"] && now["model"] == row["id"] {
                    facts.push(name.to_owned());
                }
            }
            if row["on"] == false {
                facts.push("off".to_owned());
            }
            if row["favourite"] == true {
                facts.push("favourite".to_owned());
            }
            if !efforts.is_empty() {
                facts.push(format!("effort {}", efforts.join("|")));
            }
            let facts = if facts.is_empty() { String::new() } else { format!("  [{}]", facts.join(", ")) };
            let name = name_of(row);
            let id = text(&row["id"]);
            lines.push(if name == id { format!("  {id}{facts}") } else { format!("  {id}  {name}{facts}") });
        }
    }
    if lines.is_empty() {
        lines.push(if with_empty { "No account is connected yet. Add one in Models." } else { "No model fits. Switched-off models show with --all." }.into());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake(RefCell<Vec<Value>>);

    impl Menu for Fake {
        fn read(&self, query: &[(&str, &str)]) -> Result<Value, DaemonError> {
            let row = |id: &str, name: &str, on: bool| json!({"id": id, "model": id, "name": name, "on": on, "efforts": ["low", "high"], "favourite": false,
                "work": {"harness": "eva", "preset": format!("lane:router-{}", name.to_lowercase().replace(' ', "-"))}});
            let router = json!({"id": "shared:router", "name": "OpenRouter", "engine": "harness", "engine_label": "Eva Native", "on": 1, "total": 3, "state": "ready", "problem": "",
                "models": [row("studio/one", "Studio One", true), row("studio/one-mini", "Studio One mini", false), row("studio/two", "Studio Two", false)]});
            let plan = json!({"id": "host:codex", "name": "ChatGPT plan", "engine": "codex", "engine_label": "Codex CLI", "on": 1, "total": 1, "state": "ready", "problem": "",
                "models": [row("", "Codex default", true), row("studio/two", "Studio Two", true), row("plan-only", "Plan Only", true)]});
            let all = [router, plan];
            let accounts: Vec<Value> = match query {
                [("account", id)] => all.into_iter().filter(|a| a["id"] == *id).collect(),
                _ => all.into_iter().map(|mut a| { list_mut(&mut a["models"]).retain(|m| m["on"] == true); a }).collect(),
            };
            Ok(json!({"accounts": accounts}))
        }

        fn change(&self, body: &Value) -> Result<Value, DaemonError> {
            self.0.borrow_mut().push(body.clone());
            Ok(if body["action"] == "check" { json!({"works": body["model"] != "studio/gone", "problem": "The provider does not know it."}) } else { json!({"ok": true}) })
        }
    }

    fn on(models: &[&str], account: Option<&str>) -> MenuAction {
        MenuAction::On { models: models.iter().map(|m| m.to_string()).collect(), account: account.map(Into::into) }
    }

    #[test]
    fn a_full_id_wins_and_an_unclear_name_changes_nothing() {
        let eva = Fake::default();
        perform(&eva, on(&["studio/one"], None)).unwrap();
        assert_eq!(eva.0.take(), [json!({"action": "show", "account": "shared:router", "models": ["studio/one"], "on": true})]);
        let two = perform(&eva, on(&["studio/one", "studio/two"], None)).unwrap_err();
        assert!(two.contains("OpenRouter") && two.contains("ChatGPT plan"), "{two}");
        assert!(perform(&eva, on(&["studio"], Some("openrouter"))).unwrap_err().contains("Several models fit"));
        assert!(perform(&eva, on(&["nothing"], None)).unwrap_err().contains("No account offers nothing"));
        assert!(eva.0.take().is_empty());
        perform(&eva, on(&["Studio Two"], Some("ChatGPT plan"))).unwrap();
        assert_eq!(eva.0.take()[0]["account"], "host:codex");
    }

    #[test]
    fn a_routine_gets_only_a_model_that_eva_native_uses_itself() {
        let eva = Fake::default();
        assert_eq!(find_own(&eva, "studio two").unwrap(), "lane:router-studio-two", "the plan in Codex has it too");
        assert_eq!(find_own(&eva, "plan-only").unwrap_err(), "Plan Only runs in Codex CLI. A routine needs a model that runs in Eva Native.");
        assert!(find_own(&eva, "nothing").unwrap_err().contains("No account offers nothing"));
        assert!(find_own(&eva, "studio").unwrap_err().contains("Several models fit"));
    }

    #[test]
    fn a_model_that_does_not_answer_its_check_is_not_added() {
        let eva = Fake::default();
        let add = |model: &str| MenuAction::Add { account: "OpenRouter".into(), model: model.into(), check: true };
        assert!(perform(&eva, add("studio/gone")).unwrap_err().contains("does not know it"));
        assert_eq!(eva.0.take().len(), 1);
        perform(&eva, add("studio/new")).unwrap();
        assert_eq!(eva.0.take()[1], json!({"action": "add", "account": "shared:router", "model": "studio/new"}));
    }

    #[test]
    fn the_menu_lists_what_is_on_and_all_of_it_on_request() {
        let eva = Fake::default();
        let lines = |all: bool, search: &[&str]| {
            let search = search.iter().map(|s| s.to_string()).collect();
            perform(&eva, MenuAction::Menu { search, all }).unwrap().1.join("\n")
        };
        assert!(lines(false, &[]).contains("studio/one  Studio One  [effort low|high]") && !lines(false, &[]).contains("mini"));
        assert!(lines(true, &["one", "mini"]).contains("studio/one-mini  Studio One mini  [off, effort low|high]"));
        assert!(!lines(true, &["one"]).contains("ChatGPT plan"));
        assert!(lines(false, &["nothing"]).contains("--all"));
    }

    #[test]
    fn the_list_says_which_model_is_the_default() {
        let mut view = Fake::default().read(&[]).unwrap();
        view["current"] = json!({"chat": {"account": "shared:router", "model": "studio/one"}, "work": null});
        let lines = menu_lines(&view, false);
        let marked: Vec<&String> = lines.iter().filter(|l| l.contains("default for")).collect();
        assert_eq!(marked, ["  studio/one  Studio One  [default for chats, effort low|high]"]);
    }

    #[test]
    fn a_default_names_its_place_and_level() {
        let eva = Fake::default();
        let action = MenuAction::Use { model: "studio/one".into(), account: None, effort: Some("high".into()), place: Place::Work };
        let said = perform(&eva, action).unwrap().1.join("");
        assert_eq!(said, "New Work sessions start with Studio One (OpenRouter, high effort).");
        assert_eq!(eva.0.take(), [json!({"action": "default", "place": "work", "account": "shared:router", "model": "studio/one", "effort": "high"})]);
    }
}

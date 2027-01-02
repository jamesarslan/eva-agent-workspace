//! The menu of models for the preview, built from the sample accounts. It asks no provider; the
//! names, prices and levels are made up.
use super::{
    agent_profiles, json, lane_not_ready, lane_off_by, model_connections, order_storage_error, query_param, PreviewState, SampleLane, Value,
};
use std::collections::BTreeMap;

const LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

#[derive(Default)]
pub(super) struct Demo {
    /// What the person chose for a model, by account and model. An empty model means the account.
    marks: BTreeMap<(String, String), Value>,
    chat: Option<Value>,
    work: Option<Value>,
    images: Option<Value>,
    refreshed: bool,
    /// Whether the next model takes over. Without a choice it does for a model of the settings file.
    takes_over: Option<bool>,
}

/// Keep the preview on sample accounts. Never ask an installed program about
/// its sign-in or persist the preview's selection outside this server.
pub(super) fn images(menu: &mut Demo, body: Option<&[u8]>) -> (&'static str, Value) {
    let mut choice = menu.images.clone().unwrap_or_else(|| {
        json!({"model":"off","daily_limit":20,"mcp":false,"whatsapp":false,"revision":0})
    });
    if let Some(body) = body {
        let input: Value = serde_json::from_slice(body).unwrap_or_default();
        if input["action"] == "check" {
            return ("200 OK", json!({"codex":true,"antigravity":true,"vertex":true}));
        }
        let next = &input["choice"];
        let model = next["model"].as_str().unwrap_or("");
        if input["action"] != "save"
            || !matches!(model, "off" | "automatic" | "codex" | "antigravity"
                | "gemini-nano-banana-3" | "gemini-nano-banana-2.1" | "gemini-3-pro-image")
            || !next["daily_limit"].as_u64().is_some_and(|n| (1..=1000).contains(&n))
            || !next["mcp"].is_boolean() || !next["whatsapp"].is_boolean()
        {
            return ("400 Bad Request", json!({"error":{"message":"Check the image settings."}}));
        }
        if next["revision"] != choice["revision"] {
            return ("409 Conflict", json!({"error":{"message":"The image settings changed elsewhere. Refresh before saving."}}));
        }
        choice = json!({"model":model, "daily_limit":next["daily_limit"],
            "mcp":model != "off" && next["mcp"] == true, "whatsapp":model != "off" && next["whatsapp"] == true,
            "revision":choice["revision"].as_u64().unwrap_or_default() + 1});
        menu.images = Some(choice.clone());
    }
    ("200 OK", json!({"choice":choice}))
}

fn route(engine: &str, profile: &str, model: &str, work: [&str; 4]) -> Value {
    json!({"engine": engine, "profile": profile, "model": model,
        "work": {"harness": work[0], "preset": work[1], "model_connection": work[2], "model": work[3]}})
}

fn row(id: &str, name: &str, efforts: &[&str], default: &str, route: Value) -> Value {
    json!({"id": id, "model": id, "name": name, "detail": "", "efforts": efforts, "default_effort": default,
        "context": 128_000, "tools": true, "images": null, "price": null, "free": false, "on": true,
        "engines": ["harness"], "route": route})
}

fn account(id: &str, name: &str, kind: [&str; 2], engine: [&str; 2], models: Vec<Value>) -> Value {
    json!({"id": id, "name": name, "kind": kind[0], "kind_label": kind[1], "engine": engine[0], "engine_label": engine[1],
        "state": "ready", "detail": "", "found": false, "local": kind[0] == "local", "doubled": false, "problem": "",
        "listed_at": 0, "stale": false, "can_refresh": false, "can_add": true, "can_check": false, "models": models})
}

/// The models of a sample OpenRouter account besides the saved ones: a short first choice of a
/// longer list, like the real one.
fn openrouter_list() -> Vec<Value> {
    let mut rows = vec![
        row("demo/coder", "Demo Coder", &LEVELS, "medium", Value::Null),
        row("demo/writer", "Demo Writer", &[], "", Value::Null),
        row("openrouter/free", "Free Router", &[], "", Value::Null),
    ];
    rows[0]["price"] = json!({"input": 0.08, "output": 0.1});
    rows[0]["images"] = json!(true);
    rows[1]["tools"] = json!(false);
    rows[2]["free"] = json!(true);
    for n in 1..=240 {
        let mut more = row(&format!("studio/model-{n}"), &format!("Studio Model {n}"), &["low", "high"], "low", Value::Null);
        more["on"] = json!(false);
        rows.push(more);
    }
    rows
}

fn accounts(st: &PreviewState, lanes: &[SampleLane]) -> Vec<Value> {
    let mut all = Vec::new();
    for profile in agent_profiles::rows(st) {
        let (id, agent) = (profile["id"].as_str().unwrap_or_default(), profile["agent"].as_str().unwrap_or_default());
        let (kind, label, engine) = match agent {
            "codex" => ("chatgpt", "ChatGPT plan", "Codex CLI"),
            "claude" => ("claude", "Claude plan", "Claude Code"),
            _ => continue,
        };
        let mut models = Vec::new();
        if agent == "codex" {
            for (model, name) in [("demo-large", "Demo Large"), ("demo-small", "Demo Small")] {
                models.push(row(model, name, &LEVELS[..4], "medium", route(agent, id, model, [agent, "default", id, model])));
            }
        }
        let mut entry = account(id, profile["label"].as_str().unwrap_or("Account"), [kind, label], [agent, engine], models);
        if profile["ready"] != true {
            entry["state"] = json!("sign_in");
            entry["detail"] = json!("Sign in to use this account.");
        }
        all.push(entry);
    }
    all.extend(host_accounts());
    let from_lane = |lane: &SampleLane| {
        let own = format!("lane:{}", lane.id);
        let mut entry = row(lane.id, "", if lane.kind == "vertex" { &LEVELS[..3] } else { &[] }, "", route("harness", "", &own, ["eva", &own, "", ""]));
        entry["model"] = json!(lane.model);
        entry
    };
    let off: &[String] = if st.models.stored { &st.models.off } else { &[] };
    for (kind, id, name, label) in [("vertex", "google", "Google Vertex", "Google Cloud sign-in"), ("openai", "local", "This computer", "Models on this computer")] {
        let mine = |owner: bool| lanes.iter().filter(move |l| l.kind == kind && !l.off_in_file && off.iter().any(|id| id == l.id) == owner);
        let models: Vec<Value> = mine(false).map(from_lane).collect();
        let turned_off: Vec<&str> = mine(true).map(|l| l.id).collect();
        if models.is_empty() && turned_off.is_empty() {
            continue;
        }
        let unused = models.is_empty();
        let label = if unused { "Not used anywhere" } else { label };
        let mut entry = account(id, name, [if id == "local" { "local" } else { "google" }, label], ["harness", "Eva Native"], models);
        if unused {
            entry["state"] = json!("off");
        } else if id == "google" {
            entry["detail"] = json!("Google sign-in found. Model access has not been tested.");
        }
        entry["turned_off"] = json!(turned_off);
        all.push(entry);
    }
    for parent in st.shared_providers.iter().filter(|p| p["account_id"].is_null() && p["enabled"] == true) {
        let id = parent["id"].as_str().unwrap_or_default();
        let provider = model_connections::provider_name(parent);
        let levels = model_connections::thinking_levels_for(parent);
        let free = parent["provider"] == "openrouter" && model_connections::is_free_model(parent["model"].as_str().unwrap_or_default());
        let mut models: Vec<Value> = Vec::new();
        for saved in st.shared_providers.iter().filter(|p| p["id"] == id || p["account_id"] == id) {
            let model = saved["model"].as_str().unwrap_or_default();
            if models.iter().any(|m| m["id"] == model) {
                continue;
            }
            let own = saved["id"].as_str().unwrap_or_default();
            let level = saved["reasoning_effort"].as_str().filter(|l| *l != "auto").unwrap_or_default();
            let mut entry = row(model, "", levels, level, route("harness", &format!("shared:{own}"), "", ["eva", &format!("lane:{own}"), "", ""]));
            entry["engines"] = json!(["harness", "omp", "pi"]);
            models.push(entry);
        }
        if parent["provider"] == "openrouter" {
            for mut listed in openrouter_list().into_iter().filter(|m| !free || model_connections::is_free_model(m["id"].as_str().unwrap_or_default())) {
                match models.iter_mut().find(|m| m["id"] == listed["id"]) {
                    Some(saved) => {
                        listed["route"] = saved["route"].take();
                        listed["engines"] = saved["engines"].take();
                        listed["on"] = json!(true);
                        *saved = listed;
                    }
                    None => models.push(listed),
                }
            }
        }
        let kind = if parent["keyless"] == true || parent["provider"] == "eva_local" { "local" } else if parent["provider"] == "openrouter" { "openrouter" } else { "api" };
        let label = if free { "OpenRouter, free models".to_owned() } else { format!("{provider} key") };
        let mut entry = account(&format!("shared:{id}"), parent["label"].as_str().unwrap_or("Account"), [kind, &label], ["harness", "Eva Native"], models);
        let open = model_connections::can_add_model(parent);
        for (key, value) in [("can_refresh", true), ("can_check", open), ("can_add", open)] {
            entry[key] = json!(value);
        }
        entry["listed_at"] = json!(if st.model_menu.refreshed { 1_700_000_600 } else { 1_700_000_000 });
        entry["stale"] = json!(!st.model_menu.refreshed);
        all.push(entry);
    }
    all.extend(omp_accounts());
    for entry in &mut all {
        finish(&st.model_menu, entry);
        let id = entry["id"].as_str().unwrap_or_default().to_owned();
        if let Some(problem) = lane_not_ready(&st.models, &id) {
            entry["problem"] = json!(problem);
            entry["fix"] = json!("key");
            entry["checked_at"] = json!(1_700_000_700);
        }
    }
    all
}

/// The agents on the sample computer with the sign-in of their own.
fn host_accounts() -> Vec<Value> {
    [("codex", "chatgpt", "ChatGPT plan", "Codex CLI"), ("claude", "claude", "Claude plan", "Claude Code")]
        .into_iter()
        .map(|(agent, kind, name, engine)| {
            let own = row("", &format!("{engine} default"), &[], "", route(agent, "", "", [agent, "default", "", ""]));
            let label = format!("{engine} sign-in on this computer");
            let mut entry = account(&format!("host:{agent}"), name, [kind, &label], [agent, engine], vec![own]);
            entry["state"] = json!("not_checked");
            entry["found"] = json!(true);
            entry["can_refresh"] = json!(true);
            entry
        })
        .collect()
}

fn omp_accounts() -> Vec<Value> {
    let kept = [
        ("anthropic", "Anthropic", "claude-sonnet-4", "Claude Sonnet 4", 5),
        ("google", "Google", "gemini-2.5-flash", "Gemini 2.5 Flash", 3),
        ("openai", "OpenAI", "gpt-5", "GPT-5", 5),
    ];
    kept.into_iter()
        .map(|(provider, name, model, title, levels)| {
            let id = format!("{provider}/{model}");
            let mut entry = row(&id, title, &LEVELS[..levels], "", route("omp", "", &id, ["omp", &id, "", ""]));
            entry["model"] = json!(model);
            entry["engines"] = json!(["omp"]);
            let label = ["omp", "Sign-in or key kept by OMP"];
            account(&format!("omp:{provider}"), &format!("{name} in OMP"), label, ["omp", "OMP"], vec![entry])
        })
        .collect()
}

fn finish(menu: &Demo, account: &mut Value) {
    let id = account["id"].as_str().unwrap_or_default().to_owned();
    let mark = |model: &str| menu.marks.get(&(id.clone(), model.to_owned())).cloned().unwrap_or(Value::Null);
    let whole = mark("")["on"].as_bool();
    let models = account["models"].as_array_mut().expect("made as a list above");
    for ((_, typed), _) in menu.marks.iter().filter(|((a, _), m)| *a == id && m["custom"] == true) {
        if !models.iter().any(|m| m["id"] == *typed) {
            models.push(row(typed, "", &[], "", Value::Null));
        }
    }
    for model in models.iter_mut() {
        let own = mark(model["id"].as_str().unwrap_or_default());
        model["favourite"] = json!(own["favourite"] == true);
        model["custom"] = json!(own["custom"] == true);
        model["effort"] = json!(own["effort"].as_str().unwrap_or_default());
        let usual = whole.unwrap_or(model["on"] == true || own["favourite"] == true || own["custom"] == true);
        model["on"] = json!(own["on"].as_bool().unwrap_or(usual));
    }
    // The agent's own choice of a model is a row, not a model.
    let named = || models.iter().filter(|m| m["id"] != "");
    let (total, on) = (named().count(), named().filter(|m| m["on"] == true).count());
    account["total"] = json!(total);
    account["on"] = json!(on);
}

/// The first model that answers, until the person chose one.
fn usual(accounts: &[Value], of_shared: Option<&str>, order: &[String]) -> Value {
    if of_shared.is_none() {
        for id in order {
            let own = |a: &Value| a["models"].as_array()?.iter().find(|m| in_order(&m["route"]).as_ref() == Some(id)).cloned();
            if let Some((a, m)) = accounts.iter().find_map(|a| own(a).map(|m| (a, m))) {
                return json!({"account": a["id"], "model": m["id"], "effort": "", "route": m["route"]});
            }
        }
    }
    let own = |a: &&Value| of_shared.is_none_or(|id| a["id"] == format!("shared:{id}"));
    let native = accounts.iter().filter(own).find(|a| a["engine"] == "harness" && a["models"][0]["route"].is_object());
    native.map_or_else(|| json!({"account": "", "model": "", "effort": "", "engine": "harness", "label": ""}), |a| {
        let first = &a["models"][0];
        json!({"account": a["id"], "model": first["id"], "effort": "", "route": first["route"]})
    })
}

/// The name of a model in the order, when Eva Native answers with it.
fn in_order(route: &Value) -> Option<String> {
    let profile = route["profile"].as_str().filter(|p| !p.is_empty());
    let lane = || route["model"].as_str().and_then(|m| m.strip_prefix("lane:"));
    profile.or_else(lane).filter(|_| route["engine"] == "harness").map(str::to_owned)
}

/// The owner's order with every lane of the file in it.
fn order(st: &PreviewState, lanes: &[SampleLane]) -> Vec<String> {
    let mut ids = if st.models.stored { st.models.order.clone() } else { Vec::new() };
    for lane in lanes {
        if !ids.iter().any(|id| id == lane.id) {
            ids.push(lane.id.to_owned());
        }
    }
    ids
}

fn next(st: &PreviewState, lanes: &[SampleLane], accounts: &[Value], chat: &Value) -> Value {
    let first = in_order(&chat["route"]);
    let of_file = first.as_deref().is_some_and(|id| lanes.iter().any(|l| l.id == id));
    let off: &[String] = if st.models.stored { &st.models.off } else { &[] };
    let rows: Vec<Value> = order(st, lanes).into_iter().filter(|id| Some(id) != first.as_ref()).filter_map(|id| {
        let known = accounts.iter().find_map(|a| {
            a["models"].as_array()?.iter().find(|m| in_order(&m["route"]).as_ref() == Some(&id)).map(|m| (a, m))
        });
        let lane = lanes.iter().find(|l| l.id == id);
        if lane.is_none() && known.is_none() || !of_file && lane.is_some_and(|l| l.kind == "cli") {
            return None;
        }
        let label = lane.map_or_else(|| known.map_or(Value::Null, |(a, _)| a["name"].clone()), |l| json!(l.label));
        let off_by = lane.map_or_else(|| off.contains(&id).then_some("owner"), |l| lane_off_by(l, off));
        let problem = lane_not_ready(&st.models, &id);
        let of = |key: &str| known.map_or_else(|| json!(""), |(_, m)| m[key].clone());
        Some(json!({"id": id, "account": known.map_or(json!(""), |(a, _)| a["id"].clone()), "row": of("id"), "effort": of("effort"),
            "name": of("name"), "model": lane.map_or_else(|| of("model"), |l| json!(l.model)), "label": label, "detail": label,
            "added": lane.is_none(), "on": off_by.is_none(), "off_in_file": off_by == Some("config"),
            "ready": problem.is_none(), "problem": problem}))
    }).collect();
    let on = st.model_menu.takes_over.unwrap_or(of_file);
    let undecided = !of_file && first.is_some() && st.model_menu.takes_over.is_none() && rows.iter().any(|r| r["on"] == true && r["ready"] == true);
    json!({"can": chat["route"]["engine"] == "harness", "on": on, "undecided": undecided, "work": of_file && on && st.model_menu.work.is_none(), "first": first,
        "changed": st.models.stored, "models": rows})
}

/// New chats start with this program. Its own models answer, so no row of the menu holds the default.
pub(super) fn start_with(st: &mut PreviewState, engine: &str) {
    let name = match engine {
        "freehand" => "FreeHand",
        "claude" => "Claude Code",
        "codex" => "Codex CLI",
        "agy" => "Antigravity",
        "omp" => "OMP",
        "pi" => "Pi",
        "classic" => "Classic",
        _ => return st.model_menu.chat = None,
    };
    st.model_menu.chat = Some(json!({"account": "", "model": "", "effort": "", "engine": engine, "label": name}));
}

/// Keep a new order of what takes over. The default stays in front of it.
fn change_next(st: &mut PreviewState, lanes: &[SampleLane], input: &Value) -> Result<(), (&'static str, Value)> {
    if st.models.fail_storage {
        return Err(("400 Bad Request", order_storage_error()));
    }
    let list = |key: &str| {
        input[key].as_array().map(|ids| ids.iter().filter_map(|id| id.as_str().map(str::to_owned)).collect::<Vec<_>>())
    };
    let first = view(st, lanes, "")["next"]["first"].as_str().map(str::to_owned);
    let off = list("off").unwrap_or_else(|| if st.models.stored { st.models.off.clone() } else { Vec::new() });
    if lanes.iter().all(|l| lane_off_by(l, &off).is_some()) {
        let message = "At least one model has to stay switched on, so this change was not made.";
        return Err(("422 Unprocessable Entity", json!({"code": "nothing_left_on", "error": message})));
    }
    let mut ids = list("order").unwrap_or_else(|| order(st, lanes));
    let kept = order(st, lanes);
    if let Some(first) = first.filter(|id| kept.contains(id)) {
        ids.retain(|id| *id != first);
        ids.insert(0, first);
    }
    if let Some(on) = input["on"].as_bool() {
        st.model_menu.takes_over = Some(on);
    }
    st.models.off = off;
    st.models.order = ids;
    st.models.stored = true;
    st.models.changed_at = Some("2026-12-06T09:12:00Z".into());
    Ok(())
}

pub(super) fn view(st: &PreviewState, lanes: &[SampleLane], query: &str) -> Value {
    let mut all = accounts(st, lanes);
    let models = |a: &mut Value| std::mem::take(a["models"].as_array_mut().expect("made as a list above"));
    if let Some(id) = query_param(query, "account") {
        all.retain(|a| a["id"] == id);
        return json!({"accounts": all});
    }
    if let Some(words) = query_param(query, "search").map(|w| w.to_lowercase()) {
        for account in &mut all {
            let mut found = models(account);
            found.retain(|m| {
                let text = format!("{} {} {}", m["id"], m["name"], account["name"]).to_lowercase();
                m["on"] != true && words.split_whitespace().all(|w| text.contains(w))
            });
            found.truncate(40);
            account["models"] = json!(found);
        }
        all.retain(|a| a["models"] != json!([]));
        return json!({"accounts": all});
    }
    let menu = &st.model_menu;
    let off: &[String] = if st.models.stored { &st.models.off } else { &[] };
    let answers: Vec<String> = order(st, lanes).into_iter()
        .filter(|id| !off.contains(id) && lane_not_ready(&st.models, id).is_none()).collect();
    let first = usual(&all, st.default_shared_provider.as_deref(), &answers);
    let (chat, work) = (menu.chat.clone().unwrap_or_else(|| first.clone()), menu.work.clone().unwrap_or(first));
    for account in &mut all {
        let mut on = models(account);
        on.retain(|m| m["on"] == true || [&chat, &work].iter().any(|c| c["account"] == account["id"] && c["model"] == m["id"]));
        account["models"] = json!(on);
    }
    let next = if st.models.feature { next(st, lanes, &all, &chat) } else { Value::Null };
    json!({"next": next, "stale": all.iter().any(|a| a["stale"] == true), "accounts": all, "current": {"chat": chat, "work": work},
        "chosen": {"chat": menu.chat.is_some(), "work": menu.work.is_some()},
        "refreshed_at": all.iter().filter_map(|a| a["listed_at"].as_i64()).filter(|at| *at > 0).min()})
}

pub(super) fn change(st: &mut PreviewState, lanes: &[SampleLane], body: &[u8]) -> (&'static str, Value) {
    let input: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let text = |key: &str| input[key].as_str().unwrap_or_default().trim().to_owned();
    let (id, model, effort) = (text("account"), text("model"), text("effort"));
    let refused = |message: &str| ("400 Bad Request", json!({"code": "bad_request", "error": message}));
    let known = accounts(st, lanes).into_iter().find(|a| a["id"] == id.as_str());
    let action = text("action");
    if known.is_none() && !matches!(action.as_str(), "refresh" | "clear_work" | "next" | "reset_next") {
        return ("404 Not Found", json!({"code": "not_found", "error": "This account is not here any more."}));
    }
    let free_only = known.as_ref().is_some_and(|a| a["kind_label"] == "OpenRouter, free models");
    let mut set = |model: &str, key: &str, value: Value| {
        let mark = st.model_menu.marks.entry((id.clone(), model.to_owned())).or_insert_with(|| json!({}));
        mark[key] = value;
    };
    match action.as_str() {
        "refresh" => {
            st.model_menu.refreshed = true;
            return ("200 OK", view(st, lanes, ""));
        }
        "show" => match input["models"].as_array().filter(|m| !m.is_empty()) {
            Some(models) => models.iter().filter_map(Value::as_str).for_each(|m| set(m, "on", input["on"].clone())),
            None => {
                st.model_menu.marks.iter_mut().filter(|((a, _), _)| *a == id).for_each(|(_, m)| m["on"] = Value::Null);
                st.model_menu.marks.entry((id, String::new())).or_insert_with(|| json!({}))["on"] = input["on"].clone();
            }
        },
        "favourite" => set(&model, "favourite", input["on"].clone()),
        "level" => set(&model, "effort", json!(effort)),
        "add" if model.is_empty() || agent_profiles::looks_private(&model) => return refused("Enter the model ID exactly as the provider writes it."),
        "add" if free_only && !model_connections::is_free_model(&model) => return refused("This account is for free models. Choose one that ends in :free."),
        "add" => {
            set(&model, "custom", json!(true));
            set(&model, "on", json!(true));
        }
        "forget" => {
            st.model_menu.marks.remove(&(id, model));
        }
        "check" => {
            let works = !model.contains("missing");
            return ("200 OK", json!({"works": works, "problem": if works { "" } else { "The model was not found." }}));
        }
        "next" => {
            if let Err(refusal) = change_next(st, lanes, &input) {
                return refusal;
            }
        }
        "add_next" => {
            let made = choose(st, lanes, known.unwrap_or_default(), &model, "", &Value::Null, "choose");
            let Some(id) = in_order(&made.1["route"]) else {
                return refused("Only a model that Eva Native uses itself can take over. Choose another one.");
            };
            let mut ids = order(st, lanes);
            ids.retain(|other| *other != id);
            let off: Vec<String> = st.models.off.iter().filter(|other| **other != id).cloned().collect();
            let at = ids.iter().rposition(|other| !off.contains(other)).map_or(0, |at| at + 1);
            ids.insert(at, id);
            if let Err(refusal) = change_next(st, lanes, &json!({"order": ids, "off": off, "on": true})) {
                return refusal;
            }
        }
        "reset_next" => {
            st.models.stored = false;
            st.model_menu.takes_over = None;
            st.model_menu.chat = None;
        }
        "choose" | "default" => return choose(st, lanes, known.unwrap_or_default(), &model, &effort, &input["place"], &action),
        "clear_work" => st.model_menu.work = None,
        _ => return refused("Choose what to change."),
    }
    ("200 OK", json!({"ok": true}))
}

fn choose(
    st: &mut PreviewState, lanes: &[SampleLane], account: Value, model: &str, effort: &str, place: &Value, action: &str,
) -> (&'static str, Value) {
    let find = |account: &Value| account["models"].as_array().and_then(|all| all.iter().find(|m| m["id"] == model)).cloned();
    let Some(mut row) = find(&account) else {
        return ("404 Not Found", json!({"code": "not_found", "error": "This model is not in the list of the account."}));
    };
    let id = account["id"].as_str().unwrap_or_default();
    if let Some(parent) = id.strip_prefix("shared:").filter(|_| row["route"].is_null()) {
        let label = format!("{} · {model}", account["name"].as_str().unwrap_or("Account"));
        let made = model_connections::add_model(st, parent, &json!({"label": label.replace('/', " "), "model": model, "reasoning_effort": "auto"}));
        if made.0 != "201 Created" {
            return made;
        }
        row = accounts(st, lanes).iter().find(|a| a["id"] == id).and_then(find).unwrap_or(row);
    }
    let picked = json!({"account": id, "model": model, "effort": effort, "route": row["route"]});
    if action == "default" {
        if place != "work" {
            let before = view(st, lanes, "")["next"]["first"].as_str().map(str::to_owned);
            st.chat_engine = row["route"]["engine"].as_str().unwrap_or("harness").to_owned();
            st.model_menu.chat = Some(picked.clone());
            if !st.models.stored {
                st.models.off.clear();
            }
            // The default before stays the first that takes over.
            if let Some(old) = before.filter(|old| in_order(&row["route"]).is_some_and(|new| new != *old)) {
                let mut ids = order(st, lanes);
                ids.retain(|id| *id != old);
                ids.insert(0, old);
                (st.models.order, st.models.stored) = (ids, true);
            }
            if let Some(lane) = in_order(&row["route"]).filter(|id| lanes.iter().any(|l| l.id == *id)) {
                let mut ids = order(st, lanes);
                ids.retain(|id| *id != lane);
                ids.insert(0, lane);
                (st.models.order, st.models.stored) = (ids, true);
            }
        }
        if place != "chat" {
            st.model_menu.work = Some(picked.clone());
        }
    }
    ("200 OK", picked)
}

#[cfg(test)]
mod image_tests {
    use super::*;

    #[test]
    fn preview_images_are_transient_and_stale_tabs_cannot_restore_an_old_choice() {
        let mut menu = Demo::default();
        let initial = images(&mut menu, None).1;
        assert_eq!(initial["choice"]["model"], "off");
        let mut choice = initial["choice"].clone();
        choice["model"] = json!("automatic");
        choice["mcp"] = json!(true);
        let save = |menu: &mut Demo, choice: &Value| {
            let body = json!({"action":"save", "choice":choice}).to_string();
            images(menu, Some(body.as_bytes()))
        };
        let saved = save(&mut menu, &choice).1;
        assert_eq!(saved["choice"]["revision"], 1);
        assert_eq!(save(&mut menu, &choice).0, "409 Conflict");
        assert_eq!(images(&mut menu, None).1, saved);
        let mut off = saved["choice"].clone();
        off["model"] = json!("off");
        assert_eq!(save(&mut menu, &off).1["choice"]["mcp"], false);
        assert_eq!(images(&mut Demo::default(), None).1, initial);
    }
}

//! The list behind /login for the page: the same ways, what is there already first, and the check
//! of a key before the page keeps it. A key only passes through here to the service that gave it.
use super::*;
use eva_endpoints::{can_chat, KeyTrouble, ModelFacts};
use eva_plugins::sign_ins::{self, Program, Service, SignIn, Way, ALL, SERVICES};
use eva_turns::plan;

/// Which program answers for a row, as the page calls it.
fn kind(way: Way) -> &'static str {
    match way {
        Way::ChatGpt => "chatgpt",
        Way::Program(_) => "program",
        Way::OpenRouter => "openrouter",
        Way::Key(_) => "key",
        Way::AnyKey => "any_key",
        Way::GoogleCloud | Way::VertexKey => "google",
        Way::Here => "local",
        Way::Address => "address",
        Way::No(_) => "no",
    }
}

fn program(way: Way) -> Option<&'static Program> {
    match way {
        Way::ChatGpt => Some(&sign_ins::CODEX),
        Way::Program(program) => Some(program),
        _ => None,
    }
}

/// The state of a coding agent that speaks the Agent Client Protocol, from what Eva knows already.
/// To ask it means to start it, and a list that opens starts no program.
fn agent_state(sign_in: Option<&str>) -> (bool, String) {
    match sign_in {
        Some("signed_in") => (true, "signed in".into()),
        Some("signed_out") => (false, "sign in".into()),
        Some("missing") | None => (false, "not installed".into()),
        _ => (false, "installed".into()),
    }
}

/// Eva's own ChatGPT sign-ins, as the page needs them.
fn own_accounts(db: &EvaDb) -> Vec<Value> {
    let accounts = plan::accounts(&db.data_dir()).list().unwrap_or_default();
    accounts.iter().map(|one| json!({"id": plan::name(&one.id), "label": one.label, "signed_in": one.signed_in, "uses_plan": one.uses_plan, "ready": one.signed_in && one.uses_plan})).collect()
}

fn how_many(count: usize) -> String {
    if count == 1 { "signed in".into() } else { format!("signed in · {count} accounts") }
}

/// The accounts of one vendor program: this computer's own sign-in (counted once even when linked)
/// and every separate saved profile.
fn program_state(host_sign_in: Option<&str>, saved: &[Value], program: &str) -> (bool, String, Vec<Value>) {
    let host_ready = host_sign_in == Some("signed_in");
    let host_missing = host_sign_in == Some("missing");
    let mut accounts = Vec::new();
    let linked_ready = saved.iter().any(|vp| vp["agent"] == program && vp["existing"] == true && vp["ready"] == true);
    if host_ready || (linked_ready && !host_missing && host_sign_in != Some("signed_out")) {
        accounts.push(json!({"id": "", "label": "This computer", "ready": true}));
    }
    for vp in saved {
        if vp["agent"] == program && vp["existing"] != true {
            let Some(id) = vp["id"].as_str() else { continue };
            let label = vp["label"].as_str().unwrap_or("");
            accounts.push(json!({"id": id, "label": label, "ready": vp["ready"] == true}));
        }
    }
    let count = accounts.iter().filter(|a| a["ready"] == true).count();
    let (ready, words) = match count {
        0 if host_missing => (false, "not installed".into()),
        0 => (false, "sign in".into()),
        n => (true, how_many(n)),
    };
    (ready, words, accounts)
}

/// What the page knows of a row: whether it can be used now, that in words, and any program accounts.
async fn state(
    one: &SignIn,
    addresses: &[String],
    saved: &[Value],
    google: bool,
    google_key: bool,
    google_sa: bool,
    own: &[Value],
) -> (bool, String, Option<Vec<Value>>) {
    if let Some(program) = program(one.way) {
        if program.agent.is_some() {
            let (ready, words) = agent_state(crate::agent_profiles::host::view(program.engine())["sign_in"].as_str());
            return (ready, words, None);
        }
        let said = crate::agent_profiles::host::check(program.engine(), false).await.unwrap_or_default();
        let (ready, words, accounts) = program_state(said["sign_in"].as_str(), saved, program.engine());
        return match own.iter().filter(|one| one["ready"] == true).count() {
            mine if one.way == Way::ChatGpt && mine > 0 => (true, how_many(mine + accounts.iter().filter(|a| a["ready"] == true).count()), Some(accounts)),
            // Eva herself can sign in without Codex.
            _ if one.way == Way::ChatGpt && !ready => (false, "sign in".into(), Some(accounts)),
            _ => (ready, words, Some(accounts)),
        };
    }
    if let Some(service) = one.service() {
        let count = addresses.iter().filter(|address| address.trim_end_matches('/') == service.address).count();
        return match count {
            0 if one.way == Way::OpenRouter => (false, "sign in".into(), None),
            0 => (false, "paste a key".into(), None),
            1 => (true, "key found · 1 model".into(), None),
            n => (true, format!("key found · {n} models"), None),
        };
    }
    let (ready, words) = match one.way {
        Way::GoogleCloud if google_key || google_sa => (true, "key or service account".into()),
        Way::GoogleCloud if google => (true, "signed in".into()),
        Way::GoogleCloud => (false, "sign in".into()),
        Way::VertexKey if google_key => (true, "key found".into()),
        Way::VertexKey | Way::AnyKey => (false, "paste a key".into()),
        Way::Address => (false, "type an address".into()),
        Way::No(_) => (false, "not possible".into()),
        _ => (false, "see what runs here".into()),
    };
    (ready, words, None)
}

/// The addresses of every model that Eva has with a key: accounts of the page and the settings file.
fn addresses(ready: &[eva_router::Lane], db: Option<&EvaDb>) -> Vec<String> {
    let of_lane = |lane: &eva_router::Lane| match &lane.kind {
        eva_router::LaneKind::OpenAi { base_url, .. } => Some(base_url.clone()),
        _ => None,
    };
    let saved = db.map(list_shared_providers).unwrap_or_default();
    ready.iter().filter_map(of_lane).chain(saved.into_iter().map(|one| one.api_base().to_string())).collect()
}

/// What a person runs to get such an agent and to sign in, in the words of its vendor. Eva shows it
/// and runs nothing of it from the page.
fn agent_words(program: &Program) -> Value {
    let command = |args: &[&str]| [&[program.command], args].concat().join(" ");
    json!({"acp": true, "installed": crate::agent_profiles::host::view(program.engine())["installed"],
        "install": program.install.here(), "install_page": program.install.page,
        "login": command(program.far), "inside": program.inside.0, "logout": command(program.logout), "inside_out": program.inside.1,
        "preset": format!("{}-login", program.engine())})
}

/// What can be used comes first, then the programs that are on this computer.
fn found_first(rows: &mut [Value]) {
    rows.sort_by_key(|row| (row["ready"] != true, row["installed"] != true));
}

fn build_rows(states: Vec<(bool, String, Option<Vec<Value>>)>, own: &[Value]) -> Vec<Value> {
    let mut rows: Vec<Value> = ALL.iter().zip(states).map(|(one, (ready, state, accounts))| {
        let mut row = json!({"id": one.id, "name": one.name, "about": one.about, "words": one.words, "rare": one.rare,
            "kind": kind(one.way), "ready": ready, "state": state, "note": one.note, "proof": one.proof, "read_on": one.seen});
        if let Some(program) = program(one.way) {
            row["agent"] = program.engine().into();
            if program.agent.is_some() {
                let words = agent_words(program);
                row.as_object_mut().into_iter().for_each(|row| row.extend(words.as_object().cloned().unwrap_or_default()));
                // What is here already is no rare way.
                row["rare"] = (one.rare && row["installed"] != true).into();
            }
        }
        if one.way == Way::ChatGpt {
            row["own"] = own.into();
        }
        if let Some(accounts) = accounts {
            row["accounts"] = accounts.into();
        }
        if let Some(service) = one.service() {
            row["page"] = service.page.into();
        }
        if let Way::No(why) = one.way {
            row["why"] = why.into();
        }
        row
    }).collect();
    found_first(&mut rows);
    rows
}

pub(super) async fn list(State(s): State<LocalState>, headers: HeaderMap) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let (cfg, db) = (Arc::clone(&s.cfg), s.db.clone());
    let known = tokio::task::spawn_blocking(move || {
        let saved = db.as_ref().and_then(|db| crate::agent_profiles::list_all(&cfg, db).ok()).unwrap_or_default();
        let own = db.as_ref().map(own_accounts).unwrap_or_default();
        let ready = cfg.ready_lanes();
        let has_google_key = cfg.google_key().is_some()
            || ready.iter().any(|l| l.kind.has_google_key());
        let has_google_sa = ready.iter().any(|l| l.kind.has_google_credentials_file());
        (addresses(&ready, db.as_ref()), saved, eva_local::presets::cached_google_credentials(), has_google_key, has_google_sa, own)
    }).await;
    let Ok((addresses, saved, google, google_key, google_sa, own)) = known else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Could not look what is signed in.");
    };
    let states = futures_util::future::join_all(ALL.iter().map(|one| state(one, &addresses, &saved, google, google_key, google_sa, &own))).await;
    Json(json!({"sign_ins": build_rows(states, &own)})).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Check {
    /// The row that was taken. Empty when the person does not say whose key it is.
    #[serde(default)]
    id: String,
    /// Only for a service that the list does not have.
    #[serde(default)]
    address: String,
    key: String,
}

type Asks<'a> = &'a dyn Fn(&str, &str) -> Result<Vec<(String, ModelFacts)>, KeyTrouble>;

/// Whether the service takes the key, and its models. Nothing is kept.
fn checked(input: &Check, ask: Asks<'_>) -> Result<Value, String> {
    let key = input.key.trim();
    let own = if input.id == "address" { Some(by_address(&input.address)?) } else { None };
    if let (Some(address), true) = (&own, key.is_empty()) {
        return without_key(address, ask);
    }
    if sign_ins::is_plan_token(key) {
        return Err("That is the token of a Claude plan. It belongs to Claude Code, so Eva does not take it. Choose Claude Code in the list to use the plan.".into());
    }
    if !eva_plugins::openrouter::is_key(key) {
        return Err("That is not a key. Copy it again, without spaces.".into());
    }
    let row_of = |service: &Service| ALL.iter().find(|one| one.service() == Some(service)).map_or("", |one| one.id);
    if let Some(address) = own.as_deref().filter(|address| sign_ins::service_at(address).is_none()) {
        let models = ask(address, key).map_err(|why| format!("{} {why}. Nothing was kept.", host_of(address)))?;
        return answered("address", host_of(address), "", address, &[], models);
    }
    let named = match own.as_deref() {
        Some(address) => sign_ins::service_at(address),
        None => ALL.iter().find(|one| one.id == input.id).and_then(SignIn::service),
    };
    let found = sign_ins::service_of(key);
    let service = match (named, found) {
        (Some(named), Some(found)) if named != found => {
            return Err(format!("This looks like a key of {}, not of {}. Choose {} in the list.", found.name, named.name, found.name));
        }
        (Some(service), _) | (None, Some(service)) => service,
        // Only the person can say which service may see it.
        (None, None) => return Ok(json!({"whose": SERVICES.iter().map(|service| json!({"id": row_of(service), "name": service.name})).collect::<Vec<_>>()})),
    };
    let models = ask(service.address, key).map_err(|why| format!("{} {why}. Nothing was kept.", service.name))?;
    answered(row_of(service), service.name, service.kind, service.address, service.first, models)
}

fn host_of(address: &str) -> &str {
    let rest = address.split("://").nth(1).unwrap_or(address);
    rest.split('/').next().unwrap_or(rest)
}

/// An address that the person typed, made whole. A plan that its provider keeps for other programs is none.
fn by_address(typed: &str) -> Result<String, String> {
    if let Some(why) = sign_ins::why_closed(typed) {
        return Err(why.into());
    }
    eva_endpoints::normalise_address(typed).map_err(|why| why.to_string())
}

/// What a service says without a key: whether it wants one, or its models.
fn without_key(address: &str, ask: Asks<'_>) -> Result<Value, String> {
    let name = sign_ins::service_at(address).map_or_else(|| host_of(address), |service| service.name);
    // A bare name mostly means its `/v1`.
    let longer = format!("{address}/v1");
    let first = if host_of(address).len() + address.find("://").map_or(0, |at| at + 3) == address.len() { ask(&longer, "") } else { Err(KeyTrouble::Odd(404)) };
    let (address, said) = if matches!(first, Err(KeyTrouble::Odd(404))) { (address, ask(address, "")) } else { (longer.as_str(), first) };
    match said {
        Ok(models) if sign_ins::service_at(address).is_none() => {
            let mut found = answered("address", name, "", address, &[], models)?;
            found["needs_key"] = false.into();
            found["address"] = address.into();
            Ok(found)
        }
        Err(KeyTrouble::Away) => Err(format!("{name} does not answer. Look at the address and at the connection of Eva's computer.")),
        Err(KeyTrouble::Odd(404)) => Err(format!("{name} lists no models at this address. Its documentation names the address, often one that ends with /v1.")),
        _ => Ok(json!({"needs_key": true, "name": name, "address": address})),
    }
}

/// What the page needs to keep a key that was taken, with the models that can chat.
fn answered(id: &str, name: &str, kind: &str, address: &str, first: &[&str], models: Vec<(String, ModelFacts)>) -> Result<Value, String> {
    let mut models: Vec<String> = models.into_iter().map(|(model, _)| model).filter(|model| can_chat(model) && shared::valid_model(model)).collect();
    if kind == "deepseek" {
        models.retain(|model| matches!(model.as_str(), "deepseek-flash" | "deepseek-v4-pro"));
    }
    models.sort_by_key(|model| first.iter().position(|first| first == model).unwrap_or(usize::MAX));
    if models.is_empty() {
        return Err(format!("{name} took the key and named no model for it. Look at the rights and the plan of the key."));
    }
    let own = kind.is_empty();
    Ok(json!({"id": id, "name": name, "models": models,
        "provider": if own { "openai_compat" } else { kind }, "base_url": if own { address } else { "" }}))
}

pub(super) async fn check(State(s): State<LocalState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    // The body holds a key, so no answer repeats a part of it.
    let Ok(input) = serde_json::from_slice::<Check>(&body) else {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Paste a key first.");
    };
    match tokio::task::spawn_blocking(move || checked(&input, &eva_endpoints::check_key)).await {
        Ok(Ok(found)) => Json(found).into_response(),
        Ok(Err(why)) => err(StatusCode::BAD_REQUEST, "key", why),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "The check did not end. Nothing was kept."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn a_key_is_shown_to_its_own_service_only_and_never_comes_back() {
        let asked = RefCell::new(Vec::new());
        let ask = |address: &str, key: &str| {
            asked.borrow_mut().push((address.to_string(), key.to_string()));
            match key {
                "sk-proj-demo-0001" | "demo-key-0001" => Ok(["demo-embed", "demo-large"].map(|model| (model.to_string(), ModelFacts::default())).to_vec()),
                _ => Err(KeyTrouble::Refused),
            }
        };
        let check = |id: &str, key: &str| checked(&Check { id: id.into(), address: String::new(), key: key.into() }, &ask);
        let found = check("", "sk-proj-demo-0001").unwrap();
        assert_eq!((found["id"].as_str(), found["provider"].as_str(), &found["models"]), (Some("openai"), Some("openai_api"), &json!(["demo-large"])));
        assert!(!found.to_string().contains("0001"));
        let own = check("kimi-plan", "demo-key-0001").unwrap();
        assert_eq!((own["provider"].as_str(), own["base_url"].as_str()), (Some("openai_compat"), Some("https://api.kimi.ai/coding/v1")));
        assert_eq!(asked.borrow().iter().map(|(address, _)| address.as_str()).collect::<Vec<_>>(), ["https://api.openai.com/v1", "https://api.kimi.ai/coding/v1"]);
        asked.borrow_mut().clear();
        // Nobody asks around whose key it is, and the token of a plan goes nowhere.
        assert_eq!(check("", "demo-key-0001").unwrap()["whose"].as_array().unwrap().len(), SERVICES.len());
        assert!(check("anthropic", "sk-ant-oat01-demo").unwrap_err().contains("belongs to Claude Code"));
        assert!(check("groq", "sk-proj-demo-0001").unwrap_err().contains("looks like a key of OpenAI"));
        assert!(asked.borrow().is_empty());
        let refused = check("openai", "sk-proj-demo-0002").unwrap_err();
        assert!(refused.contains("OpenAI does not take this key. Nothing was kept.") && !refused.contains("0002"));
    }

    #[test]
    fn every_service_goes_to_the_address_that_the_accounts_use() {
        for service in SERVICES {
            let fixed = match service.kind {
                "" => continue,
                "openrouter" => OPENROUTER_API_BASE,
                "xai" => XAI_API_BASE,
                "deepseek" => DEEPSEEK_API_BASE,
                kind => HOSTED_APIS.iter().find(|(id, ..)| *id == kind).expect(kind).2,
            };
            assert_eq!(fixed, service.address, "{}", service.name);
        }
        assert_eq!(HOSTED_APIS.len() + 3, SERVICES.iter().filter(|service| !service.kind.is_empty()).count());
    }

    #[test]
    fn saved_profiles_count_and_linked_profile_is_counted_once() {
        let studio = "vp_0123456789abcdef0123456789abcdef";
        let personal = "vp_1123456789abcdef0123456789abcdef";
        let linked = "vp_2223456789abcdef0123456789abcdef";
        let saved = vec![
            json!({"id": studio, "label": "Studio", "agent": "codex", "ready": true, "existing": false}),
            json!({"id": personal, "label": "Personal", "agent": "codex", "ready": false, "existing": false}),
            json!({"id": linked, "label": "Host link", "agent": "codex", "ready": true, "existing": true}),
        ];

        // Saved profile alone makes the row ready even when the computer's own sign-in is signed out.
        let (ready, words, accounts) = program_state(Some("signed_out"), &saved[..1], "codex");
        assert_eq!((ready, words.as_str()), (true, "signed in"));
        assert_eq!(accounts, vec![json!({"id": studio, "label": "Studio", "ready": true})]);

        // Computer's own sign-in + separate profile = 2 accounts; linked profile is counted once.
        let (ready, words, accounts) = program_state(Some("signed_in"), &saved, "codex");
        assert_eq!((ready, words.as_str()), (true, "signed in · 2 accounts"));
        assert_eq!(accounts, vec![
            json!({"id": "", "label": "This computer", "ready": true}),
            json!({"id": studio, "label": "Studio", "ready": true}),
            json!({"id": personal, "label": "Personal", "ready": false}),
        ]);

        // Computer's own sign-in + linked profile alone = 1 account ("signed in").
        let (ready, words, accounts) = program_state(Some("signed_in"), &saved[2..], "codex");
        assert_eq!((ready, words.as_str()), (true, "signed in"));
        assert_eq!(accounts, vec![json!({"id": "", "label": "This computer", "ready": true})]);

        // Signed out computer + stale linked profile only = not ready.
        let (ready, words, accounts) = program_state(Some("signed_out"), &saved[2..], "codex");
        assert_eq!((ready, words.as_str()), (false, "sign in"));
        assert!(accounts.is_empty());

        // Missing program with no profiles.
        let (ready, words, accounts) = program_state(Some("missing"), &[], "agy");
        assert_eq!((ready, words.as_str()), (false, "not installed"));
        assert!(accounts.is_empty());

        // Row JSON carries "accounts" on program rows and sorts ready rows first.
        let states: Vec<_> = ALL.iter().map(|one| match program(one.way) {
            Some(program) if program.command == "codex" => {
                let (r, w, a) = program_state(Some("signed_out"), &saved[..1], "codex");
                (r, w, Some(a))
            }
            Some(other) => {
                let (r, w, a) = program_state(Some("signed_out"), &[], other.command);
                (r, w, Some(a))
            }
            None => (false, "paste a key".into(), None),
        }).collect();
        let rows = build_rows(states, &[]);
        let chatgpt = rows.iter().find(|r| r["id"] == "chatgpt").unwrap();
        assert_eq!(chatgpt["ready"], true);
        assert_eq!(chatgpt["state"], "signed in");
        assert_eq!(chatgpt["accounts"], json!([{"id": studio, "label": "Studio", "ready": true}]));
        assert_eq!(rows[0]["id"], "chatgpt");
        let openai = rows.iter().find(|r| r["id"] == "openai").unwrap();
        assert!(openai.get("accounts").is_none());
    }

    #[test]
    fn a_program_that_signs_in_by_itself_is_shown_with_its_own_commands_and_nothing_is_claimed() {
        assert_eq!(agent_state(Some("signed_in")), (true, "signed in".into()));
        for (said, words) in [(Some("not_checked"), "installed"), (Some("unclear"), "installed"), (Some("signed_out"), "sign in"), (Some("missing"), "not installed"), (None, "not installed")] {
            assert_eq!(agent_state(said), (false, words.into()));
        }
        let own = [json!({"id": "cg_0123456789ab", "label": "person@example.com", "signed_in": true, "uses_plan": true, "ready": true})];
        let rows = build_rows(ALL.iter().map(|_| (false, String::new(), None)).collect(), &own);
        assert_eq!(rows.len(), ALL.len());
        for one in ALL {
            let row = rows.iter().find(|row| row["id"] == one.id).unwrap();
            assert_eq!((row["note"].as_str(), row["proof"].as_str()), (Some(one.note), Some(one.proof)));
            assert_eq!(row.get("own").is_some(), one.id == "chatgpt");
            if program(one.way).is_none_or(|program| program.agent.is_none()) { continue }
            // The terminal of the page has a fixed command for each, and it is the same one.
            let preset = eva_terminal::QuickCommand::parse(row["preset"].as_str().unwrap()).unwrap();
            assert_eq!(row["login"], preset.command_preview());
            assert!(row["install_page"].as_str().unwrap().starts_with("https://"));
        }
    }

    #[test]
    fn what_is_on_this_computer_comes_before_what_is_not() {
        let mut rows = vec![json!({"id": "chatgpt", "ready": false}), json!({"id": "grok", "ready": false, "installed": false}),
            json!({"id": "copilot", "ready": false, "installed": true}), json!({"id": "openrouter", "ready": true})];
        found_first(&mut rows);
        assert_eq!(rows.iter().map(|row| row["id"].as_str().unwrap()).collect::<Vec<_>>(), ["openrouter", "copilot", "chatgpt", "grok"]);
    }

    #[test]
    fn a_service_of_ones_own_is_checked_by_its_address() {
        let asked = RefCell::new(Vec::new());
        let ask = |address: &str, key: &str| {
            asked.borrow_mut().push((address.to_string(), key.to_string()));
            match (address, key) {
                ("https://api.example.com/v1", "demo-key-0001") | ("https://open.example.com/v1", "") => Ok(vec![("demo-large".to_string(), ModelFacts::default())]),
                ("https://api.example.com/v1", _) => Err(KeyTrouble::Refused),
                ("https://away.example.com/v1", _) => Err(KeyTrouble::Away),
                _ => Err(KeyTrouble::Odd(404)),
            }
        };
        let check = |address: &str, key: &str| checked(&Check { id: "address".into(), address: address.into(), key: key.into() }, &ask);
        let wants = check("api.example.com", "").unwrap();
        assert_eq!((wants["needs_key"].as_bool(), wants["address"].as_str(), wants["name"].as_str()), (Some(true), Some("https://api.example.com/v1"), Some("api.example.com")));
        let found = check("https://api.example.com/v1/chat/completions", "demo-key-0001").unwrap();
        assert_eq!((found["provider"].as_str(), found["base_url"].as_str(), &found["models"]), (Some("openai_compat"), Some("https://api.example.com/v1"), &json!(["demo-large"])));
        assert!(!found.to_string().contains("0001"));
        let open = check("open.example.com", "").unwrap();
        assert_eq!((open["needs_key"].as_bool(), open["base_url"].as_str()), (Some(false), Some("https://open.example.com/v1")));
        assert!(check("https://away.example.com/v1", "").unwrap_err().contains("does not answer"));
        assert!(check("https://api.example.com/other", "").unwrap_err().contains("lists no models"));
        assert!(check("https://api.example.com/v1", "demo-key-0002").unwrap_err().ends_with("Nothing was kept."));
        asked.borrow_mut().clear();
        // A plan that its provider keeps for other programs is asked about nothing.
        assert!(check("https://api.z.ai/api/coding/paas/v4", "demo-key-0001").unwrap_err().contains("only in the programs that it names"));
        assert!(check("http://example.com/v1", "demo-key-0001").is_err());
        assert!(asked.borrow().is_empty());
    }
}

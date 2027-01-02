use super::*;
use std::sync::Mutex;

struct Fake {
    openrouter: Result<Vec<Listed>, &'static str>,
    asked: Mutex<Vec<String>>,
}

impl Fake {
    fn new(openrouter: Result<Vec<Listed>, &'static str>) -> Self {
        Self { openrouter, asked: Mutex::default() }
    }
}

impl Services for Fake {
    fn openrouter(&self) -> Result<Vec<Listed>, &'static str> {
        self.asked.lock().unwrap().push("openrouter".into());
        self.openrouter.clone()
    }
    fn models(&self, base: &str, _key: &str) -> Result<Vec<Listed>, &'static str> {
        self.asked.lock().unwrap().push(base.into());
        Ok(vec![Listed { id: "qwen-demo".into(), context: Some(8192), ..Default::default() }])
    }
    fn try_model(&self, rec: &SharedProviderRecord, key: &str) -> Result<(), String> {
        assert!(key.starts_with("fake-"));
        self.asked.lock().unwrap().push(rec.model.clone());
        if rec.model.contains("missing") { Err("The model was not found.".into()) } else { Ok(()) }
    }
}

fn listed(id: &str, efforts: &[&str], price: f64) -> Listed {
    Listed {
        id: id.into(),
        name: id.rsplit('/').next().unwrap().into(),
        efforts: efforts.iter().map(|e| e.to_string()).collect(),
        default_effort: efforts.first().copied().unwrap_or_default().into(),
        tools: Some(true),
        input: Some(price),
        output: Some(price),
        ..Default::default()
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    db: EvaDb,
    cfg: EvaConfig,
    account: String,
}

fn setup(model: &str) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    let cfg: EvaConfig = toml::from_str(
        r#"
[[lanes]]
id = "vertex-main"
label = "Vertex Main"
kind = "vertex"
enabled = true
project_id = "example-project"
location = "global"
model = "gemini-4-neon"
"#,
    )
    .unwrap();
    let rec = new_openrouter_sign_in("Router".into(), model.into(), "auto".into());
    shared::save_reviewed_provider(&db, "owner", &rec, "fake-key-value", false, true, None).unwrap();
    Setup { _dir: dir, db, cfg, account: rec.connection_id() }
}

impl Setup {
    fn facts(&self) -> Facts {
        Facts::read(&self.cfg, &self.db, (OmpCapabilities::default(), false)).unwrap()
    }
    fn account(&self) -> Account {
        self.facts().accounts().into_iter().find(|a| a.id == self.account).unwrap()
    }
    fn ids(&self, on: bool) -> Vec<String> {
        self.account().models.into_iter().filter(|m| m.on == on).map(|m| m.id).collect()
    }
    fn refresh(&self, list: Result<Vec<Listed>, &'static str>) {
        refresh_services(&self.db, &Fake::new(list), &[self.account.clone()]).unwrap();
    }
    fn show(&self, models: &[&str], on: bool) {
        let models: Vec<_> = models.iter().map(|m| m.to_string()).collect();
        store::show(&mut self.db.open_conn().unwrap(), &self.account, &models, on).unwrap();
    }
}

#[test]
fn an_account_shows_its_list_with_the_levels_the_provider_named() {
    let s = setup("studio/first");
    // Nothing was asked yet, so only the saved model is there and the list counts as old.
    assert_eq!(s.ids(true), ["studio/first"]);
    assert!(s.account().stale && s.account().listed_at == 0);

    s.refresh(Ok(vec![listed("studio/first", &["low", "high"], 1.), listed("studio/free", &[], 0.)]));
    let account = s.account();
    assert!(!account.stale && account.problem.is_empty());
    assert_eq!((account.total, account.on), (2, 2));
    let first = &account.models[0];
    assert_eq!((first.efforts.as_slice(), first.default_effort.as_str()), (&["low".to_string(), "high".into()][..], "high"));
    assert!(!first.own_effort);
    assert_eq!(first.route.as_ref().unwrap().profile, s.account);
    assert!(!first.free && account.models[1].free && account.models[1].efforts.is_empty());
    assert!(account.models[1].route.is_none(), "a model nobody chose has no entry yet");

    // A provider that does not answer never empties the menu.
    s.refresh(Err("Eva could not reach this service. The last list is kept."));
    assert_eq!(s.account().total, 2);
    assert!(s.account().problem.contains("could not reach"));
}

#[test]
fn a_long_list_starts_with_a_first_choice_and_keeps_every_switch() {
    let s = setup("studio/first");
    let mut models: Vec<_> = (0..200).map(|n| listed(&format!("studio/m{n:03}"), &[], 1.)).collect();
    models[7].suggested = true;
    s.refresh(Ok(models.clone()));
    assert_eq!(s.ids(true), ["studio/first", "studio/m007"]);

    s.show(&["studio/m100"], true);
    s.show(&["studio/m007"], false);
    assert_eq!(s.ids(true), ["studio/first", "studio/m100"]);
    // A new list does not undo what the owner switched.
    models.push(listed("studio/new", &[], 1.));
    s.refresh(Ok(models));
    assert_eq!(s.ids(true), ["studio/first", "studio/m100"]);

    // All or none counts for models that appear later, too.
    s.show(&[], true);
    assert_eq!(s.account().on, 202);
    s.show(&[], false);
    assert!(s.ids(true).is_empty());
    store::star(&s.db.open_conn().unwrap(), &s.account, "studio/m001", true).unwrap();
    assert_eq!(s.ids(true), ["studio/m001"], "a starred model stays in the menu");
}

#[test]
fn a_search_finds_models_that_are_switched_off_and_a_level_is_remembered() {
    let s = setup("studio/first");
    let mut models: Vec<_> = (0..200).map(|n| listed(&format!("studio/m{n:03}"), &["low", "high"], 1.)).collect();
    models[7].suggested = true;
    s.refresh(Ok(models));
    let found = |words: &str| view(&s.cfg, &s.db, &s.facts(), None, Some(words)).unwrap()["accounts"].clone();
    assert_eq!(found("STUDIO m019")[0]["models"][0]["id"], "studio/m019");
    assert_eq!(found("studio")[0]["models"].as_array().unwrap().len(), FOUND);
    // One that is in the menu already, or fits only one of the words, is not an answer.
    assert_eq!((found("m007"), found("m019 other"), found("  ")), (json!([]), json!([]), json!([])));

    let level = |model: &str, effort: &str| act(&s.cfg, &s.db, "owner",
        Action::Level { account: s.account.clone(), model: model.into(), effort: effort.into() });
    level("studio/m007", "high").unwrap();
    assert_eq!(s.account().models.iter().find(|m| m.id == "studio/m007").unwrap().effort, "high");
    assert!(level("studio/m007", "max").is_err() && level("studio/nothing", "low").is_err());
    level("studio/m007", "").unwrap();
    assert_eq!(s.account().models.iter().find(|m| m.id == "studio/m007").unwrap().effort, "");
}

#[test]
fn choosing_a_model_twice_makes_one_entry_and_a_default_carries_its_level() {
    let s = setup("studio/first");
    s.refresh(Ok(vec![listed("studio/first", &[], 1.), listed("studio/second", &["low", "high"], 1.)]));
    let pick = choose(&s.cfg, &s.db, "owner", &s.account, "studio/second", "high").unwrap();
    assert!(pick.route.profile.starts_with("shared:model-") && pick.route.model.is_empty());
    assert_eq!(chosen(&pick)["chat_model"], "thinking:high");
    assert_eq!(chosen(&pick)["work"]["preset"], format!("lane:{}", &pick.route.profile["shared:".len()..]));
    let again = choose(&s.cfg, &s.db, "owner", &s.account, "studio/second", "").unwrap();
    assert_eq!(again.route, pick.route);
    assert!(choose(&s.cfg, &s.db, "owner", &s.account, "studio/second", "max").is_err());
    assert!(choose(&s.cfg, &s.db, "owner", &s.account, "studio/unknown", "").is_err());

    // The saved default holds the level itself, so a phone and a messenger use it as well.
    let saved = set_default(&s.cfg, &s.db, "owner", Place::Chat, pick).unwrap();
    let rec = provider_default(&s.db, "eva").unwrap();
    assert_eq!((rec.model.as_str(), rec.reasoning_effort.as_str()), ("studio/second", "high"));
    assert_eq!(saved["route"]["profile"], rec.connection_id());
    let now = view(&s.cfg, &s.db, &s.facts(), None, None).unwrap();
    assert_eq!((&now["current"]["chat"]["account"], &now["current"]["chat"]["model"]), (&json!(s.account), &json!("studio/second")));
    assert_eq!(now["current"]["chat"]["effort"], "high");
}

#[test]
fn a_model_from_the_settings_becomes_the_default_with_a_level() {
    let s = setup("studio/first");
    let pick = choose(&s.cfg, &s.db, "owner", GOOGLE, "vertex-main", "high").unwrap();
    assert_eq!(chosen(&pick)["chat_model"], "lane:vertex-main:high");
    set_default(&s.cfg, &s.db, "owner", Place::All, pick).unwrap();
    let level = |lane| unnamed_choice(&s.db, ChatEngine::Harness, None, Some(lane));
    assert_eq!(level("vertex-main").as_deref(), Some("thinking:high"));
    assert_eq!(level("another"), None);
    assert_eq!(unnamed_choice(&s.db, ChatEngine::Codex, None, None), None);
    let work = work_default(&s.db).unwrap();
    assert_eq!(work.work_fields(), ("lane:vertex-main".into(), "thinking:high".into()));
    let now = view(&s.cfg, &s.db, &s.facts(), None, None).unwrap();
    assert_eq!((&now["current"]["work"]["model"], &now["current"]["work"]["effort"]), (&json!("vertex-main"), &json!("high")));
}

#[test]
fn a_later_choice_for_work_replaces_the_default_and_a_removed_account_ends_it() {
    let s = setup("studio/first");
    let work = |engine: &str| {
        let pick = Pick { route: vendor_route(engine, "", "demo"), ..Default::default() };
        set_default(&s.cfg, &s.db, "owner", Place::Work, pick).unwrap();
    };
    let chosen = || work_default(&s.db).map(|p| p.route.work.harness);
    // A choice for one program leaves the default of another one alone.
    let conn = s.db.open_conn().unwrap();
    work("claude");
    release_work(&conn, Some("omp"), "owner").unwrap();
    assert_eq!(chosen().as_deref(), Some("claude"));
    release_work(&conn, Some("claude"), "owner").unwrap();
    assert_eq!(chosen(), None);

    // The default sign-in counts for new projects too. A default for Chat alone does not.
    let codex = "vp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    crate::agent_profiles::seed_test(&s.db, codex, "codex", "chatgpt", "sample");
    work("claude");
    let chat = Pick { route: vendor_route("codex", codex, "demo"), ..Default::default() };
    set_default(&s.cfg, &s.db, "owner", Place::Chat, chat.clone()).unwrap();
    assert_eq!(chosen().as_deref(), Some("claude"));
    crate::agent_profiles::set_preferred_profile(&s.db, codex, "owner").unwrap();
    assert_eq!(chosen(), None);

    // Work never starts with an account that is gone.
    set_default(&s.cfg, &s.db, "owner", Place::Work, chat).unwrap();
    assert_eq!(chosen().as_deref(), Some("codex"));
    conn.execute("DELETE FROM agent_profiles", []).unwrap();
    assert_eq!(chosen(), None);
    let pick = choose(&s.cfg, &s.db, "owner", &s.account, "studio/first", "").unwrap();
    set_default(&s.cfg, &s.db, "owner", Place::Work, pick).unwrap();
    assert_eq!(chosen().as_deref(), Some("eva"));
    shared::write_setting(&conn, MODEL_ROUTER_PROVIDERS_KEY, &Vec::<SharedProviderRecord>::new(), "owner").unwrap();
    assert_eq!(chosen(), None);
}

fn two_lanes() -> Setup {
    let mut s = setup("studio/first");
    s.cfg.lanes.push(toml::from_str("id = \"local-llm\"\nlabel = \"Demo server\"\nkind = \"openai\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"demo-7b\"").unwrap());
    s
}

impl Setup {
    fn act(&self, action: Value) -> Result<Value, LocalError> {
        act(&self.cfg, &self.db, "owner", serde_json::from_value(action).unwrap())
    }
    fn next(&self) -> Value {
        view(&self.cfg, &self.db, &self.facts(), None, None).unwrap()["next"].clone()
    }
    fn takes_over(&self) -> Vec<String> {
        self.next()["models"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_owned()).collect()
    }
}

#[test]
fn the_page_reads_what_answers_and_what_takes_over_from_one_place() {
    let s = two_lanes();
    // The model that answers is never number one of a second list.
    assert_eq!(s.next()["first"], "vertex-main");
    assert_eq!(s.takes_over(), ["local-llm"]);
    assert_eq!((s.next()["can"].as_bool(), s.next()["on"].as_bool()), (Some(true), Some(true)));

    // Another default: the one before stands in for it.
    s.act(json!({"action": "default", "place": "chat", "account": "local", "model": "local-llm"})).unwrap();
    assert_eq!((s.next()["first"].as_str(), s.takes_over()), (Some("local-llm"), vec!["vertex-main".to_string()]));
    // Choosing the local model alone is not consent to send its chats or Work to Google.
    assert_eq!(s.next()["undecided"], true);
    assert_eq!(s.next()["work"], false);
    s.act(json!({"action": "next", "on": true})).unwrap();
    assert_eq!(s.next()["work"], true);
    s.act(json!({"action": "next", "off": ["vertex-main"]})).unwrap();
    s.act(json!({"action": "add_next", "account": s.account, "model": "studio/first"})).unwrap();
    assert_eq!((s.next()["on"].as_bool(), s.next()["work"].as_bool()), (Some(true), Some(false)));
    s.act(json!({"action": "next", "order": ["vertex-main"], "off": []})).unwrap();
    s.act(json!({"action": "default", "place": "work", "account": s.account, "model": "studio/first"})).unwrap();
    assert_eq!(s.next()["work"], false);

    // An account that the owner adds, and puts before the others.
    let id = s.act(json!({"action": "add_next", "account": s.account, "model": "studio/first"})).unwrap()["id"].as_str().unwrap().to_owned();
    assert_eq!(id, s.account);
    assert_eq!(s.takes_over(), ["vertex-main", id.as_str()]);
    s.act(json!({"action": "next", "order": [id, "vertex-main"]})).unwrap();
    let row = s.next()["models"][0].clone();
    assert_eq!((row["account"].as_str(), row["row"].as_str(), row["detail"].as_str(), row["added"].as_bool()),
        (Some(s.account.as_str()), Some("studio/first"), Some("Router"), Some(true)));
    // Routines and notes never ask an account that was added for Chat.
    assert_eq!(s.cfg.effective_lanes().iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["local-llm", "vertex-main"]);

    // Left out, back in, and gone for good.
    s.act(json!({"action": "next", "off": [id]})).unwrap();
    assert_eq!(s.next()["models"][0]["on"], false);
    s.act(json!({"action": "add_next", "account": s.account, "model": "studio/first"})).unwrap();
    assert_eq!((s.takes_over(), s.next()["models"][1]["on"].as_bool()), (vec!["vertex-main".to_string(), id.clone()], Some(true)));
    s.act(json!({"action": "next", "order": ["vertex-main"]})).unwrap();
    assert_eq!((s.next()["first"].as_str(), s.takes_over()), (Some("local-llm"), vec!["vertex-main".to_string()]));

    // The order of the settings file again.
    s.act(json!({"action": "reset_next"})).unwrap();
    assert_eq!((s.next()["first"].as_str(), s.next()["changed"].as_bool()), (Some("vertex-main"), Some(false)));
}

#[test]
fn a_model_of_an_account_answers_alone_until_the_owner_lets_another_take_over() {
    let s = two_lanes();
    s.act(json!({"action": "default", "place": "chat", "account": s.account, "model": "studio/first"})).unwrap();
    s.act(json!({"action": "next", "order": ["local-llm", "vertex-main"]})).unwrap();
    let now = s.next();
    assert_eq!((now["first"].as_str(), now["can"].as_bool(), now["on"].as_bool()), (Some(s.account.as_str()), Some(true), Some(false)));
    s.act(json!({"action": "next", "on": true})).unwrap();
    assert_eq!((s.next()["on"].as_bool(), s.takes_over()), (Some(true), vec!["local-llm".to_string(), "vertex-main".into()]));
    // It cannot stand in for itself.
    assert!(s.act(json!({"action": "add_next", "account": s.account, "model": "studio/first"})).is_err());
    // It answers without any model in the settings file, and nothing says that Eva cannot answer.
    let alone = EvaConfig { lanes: Vec::new(), ..s.cfg.clone() };
    let order = crate::model_order::order_json(&alone, &s.db);
    assert_eq!(order["chats"]["id"], json!(s.account));
    assert!(!order["notes"].to_string().contains("cannot answer"), "{}", order["notes"]);
}

#[test]
fn a_new_default_keeps_the_old_one_behind_it_and_the_switch_as_it_was() {
    let s = two_lanes();
    let start = |account: &str, model: &str| {
        s.act(json!({"action": "default", "place": "chat", "account": account, "model": model})).unwrap();
        let now = s.next();
        (now["on"] == true, now["undecided"] == true, s.takes_over())
    };
    // Nobody said yet whether another provider may answer for the account, so the page asks.
    assert_eq!(start(&s.account, "studio/first"), (false, true, vec!["vertex-main".to_string(), "local-llm".into()]));
    s.act(json!({"action": "next", "on": true})).unwrap();
    assert_eq!((s.next()["on"].as_bool(), s.next()["undecided"].as_bool()), (Some(true), Some(false)));
    // The account comes right behind the next default, and again the other way round.
    assert_eq!(start("local", "local-llm"), (true, false, vec![s.account.clone(), "vertex-main".into()]));
    assert_eq!(start(&s.account, "studio/first"), (true, false, vec!["local-llm".to_string(), "vertex-main".into()]));

    // Switched off stays off.
    s.act(json!({"action": "next", "on": false})).unwrap();
    assert_eq!(start("local", "local-llm"), (false, false, vec![s.account.clone(), "vertex-main".into()]));
    assert_eq!(start(&s.account, "studio/first"), (false, false, vec!["local-llm".to_string(), "vertex-main".into()]));

    // An account that needs a repair does not come along.
    let s = two_lanes();
    s.act(json!({"action": "default", "place": "chat", "account": s.account, "model": "studio/first"})).unwrap();
    health::failed(&s.db, &s.account, "The model server rejected access. Check this connection in Models.");
    s.act(json!({"action": "default", "place": "chat", "account": "local", "model": "local-llm"})).unwrap();
    assert_eq!(s.takes_over(), ["vertex-main"]);
}

#[test]
fn an_account_stays_on_the_page_when_its_model_is_turned_off() {
    let s = two_lanes();
    let local = || s.facts().accounts().into_iter().find(|a| a.id == THIS_COMPUTER).unwrap();
    assert_eq!((local().state, local().models.len()), ("ready", 1));
    s.act(json!({"action": "next", "off": ["local-llm"]})).unwrap();
    let account = local();
    assert_eq!((account.state, account.models.len(), account.turned_off), ("off", 0, vec!["local-llm".to_string()]));
    // Nobody can choose it before it is used again.
    assert!(s.act(json!({"action": "default", "place": "chat", "account": "local", "model": "local-llm"})).is_err());
    s.act(json!({"action": "next", "off": []})).unwrap();
    assert_eq!((local().state, local().turned_off.len()), ("ready", 0));
}

#[test]
fn putting_a_model_first_in_the_order_makes_it_the_one_new_chats_start_with() {
    let s = two_lanes();
    s.act(json!({"action": "default", "place": "chat", "account": s.account, "model": "studio/first"})).unwrap();
    // The way of the terminal, the phone app and older pages.
    let first = Change { first: Some("local-llm".into()), ..Default::default() };
    let order = crate::model_order::change(&s.cfg, &s.db, &first, crate::model_order::BY_COMPUTER, "owner").unwrap();
    assert_eq!((order["chats"]["start"].as_str(), order["chats"]["id"].as_str()), (Some("order"), Some("local-llm")));
    let menu = view(&s.cfg, &s.db, &s.facts(), None, None).unwrap();
    assert_eq!((menu["current"]["chat"]["model"].as_str(), menu["next"]["first"].as_str()), (Some("local-llm"), Some("local-llm")));
    assert!(crate::local::native_lanes(&s.cfg, &s.db).iter().map(|l| l.id.as_str()).eq(["local-llm"]));
    assert_eq!(menu["next"]["undecided"], true);
}

#[test]
fn without_takeover_the_order_ends_after_its_first_model_and_the_work_default_stays_on() {
    let s = two_lanes();
    s.act(json!({"action": "next", "on": false})).unwrap();
    assert!(crate::local::native_lanes(&s.cfg, &s.db).iter().map(|l| l.id.as_str()).eq(["vertex-main"]));
    s.act(json!({"action": "default", "place": "work", "account": "local", "model": "local-llm"})).unwrap();
    let refused = s.act(json!({"action": "next", "off": ["local-llm"]})).unwrap_err();
    assert!(refused.to_string().contains("New Work sessions start with Demo 7B"), "{refused}");
}

#[test]
fn the_wish_of_a_person_changes_the_same_order_as_the_page() {
    let s = two_lanes();
    let say = |change: &str, model: &str| {
        let wish = wish::plan(&s.cfg, &s.db, change, model)?;
        let asked = format!("{} {}", wish.title, wish.body);
        wish::carry_out(&s.cfg, &s.db, "owner", wish).map(|now| (asked, now.to_string()))
    };
    let first = || s.next()["first"].as_str().unwrap().to_owned();
    // "Make the local model my default."
    let (asked, now) = say("default", "local model").unwrap();
    assert!(asked.contains("Start new chats with Demo 7B") && asked.contains("Until now they start with Gemini 4 Neon"), "{asked}");
    assert!(now.starts_with("New chats start with Demo 7B"), "{now}");
    assert_eq!((first().as_str(), s.takes_over()), ("local-llm", vec!["vertex-main".to_string()]));

    // "Ask the router when it does not answer": a model that was not in the order comes right behind it.
    let (asked, now) = say("take_over", "router studio first").unwrap();
    assert!(asked.contains("When Demo 7B") && asked.contains("Eva sends the chat to"), "{asked}");
    assert!(now.contains("these take over in this order"), "{now}");
    assert_eq!(s.takes_over(), [s.account.as_str(), "vertex-main"]);

    // "Never use Gemini", and back again in front.
    say("leave_out", "gemini").unwrap();
    assert_eq!(s.next()["models"][1]["on"], false);
    let twice = say("leave_out", "gemini").unwrap_err();
    assert!(twice.contains("nothing to change"), "{twice}");
    say("take_over", "gemini").unwrap();
    assert_eq!((s.takes_over(), s.next()["models"][0]["on"].as_bool()), (vec!["vertex-main".to_string(), s.account.clone()], Some(true)));

    // A model that was left out can also come back as the default.
    say("leave_out", "vertex main").unwrap();
    say("default", "vertex main").unwrap();
    assert_eq!(first(), "vertex-main");
    // Its label does not say that it runs here.
    say("leave_out", "local model").unwrap();
    say("take_over", "local model").unwrap();
    assert_eq!((s.takes_over()[0].as_str(), s.next()["models"][0]["on"].as_bool()), ("local-llm", Some(true)));
    say("default", "local model").unwrap();

    let (_, now) = say("only_default", "").unwrap();
    assert!(now.ends_with("No other model takes over."), "{now}");
    assert!(say("only_default", "").is_err() && say("leave_out", "local model").unwrap_err().contains("Make another model the default first"));
    assert!(say("default", "no such model").unwrap_err().contains("The ones in use are Demo 7B"));
}

#[test]
fn a_typed_model_is_kept_checked_only_on_request_and_removed_again() {
    let s = setup("studio/first");
    let fake = Fake::new(Ok(vec![]));
    add(&s.cfg, &s.db, &s.account, " studio/typed ").unwrap();
    assert!(s.ids(true).contains(&"studio/typed".to_string()));
    assert!(fake.asked.lock().unwrap().is_empty());
    assert_eq!(check(&s.db, &fake, &s.account, "studio/typed").unwrap()["works"], true);
    let bad = check(&s.db, &fake, &s.account, "studio/missing").unwrap();
    assert_eq!((&bad["works"], &bad["problem"]), (&json!(false), &json!("The model was not found.")));
    assert_eq!(*fake.asked.lock().unwrap(), ["studio/typed", "studio/missing"]);
    for wrong in ["", "https://example.com/model", "two words", "sk-example-value"] {
        assert!(add(&s.cfg, &s.db, &s.account, wrong).is_err(), "{wrong}");
    }
    assert!(store::drop_custom(&s.db.open_conn().unwrap(), &s.account, "studio/typed").unwrap());
    assert!(!s.ids(true).contains(&"studio/typed".to_string()));
}

#[test]
fn a_free_account_lists_and_takes_free_models_only() {
    let s = setup("openrouter/free");
    // A previous paid setup may have saved a custom model under the same ID.
    store::add_custom(&s.db.open_conn().unwrap(), &s.account, "studio/paid-before").unwrap();
    s.refresh(Ok(vec![listed("studio/paid", &[], 1.), listed("studio/open:free", &[], 0.),
        listed("studio/temporarily-zero", &[], 0.)]));
    assert_eq!(s.ids(true), ["openrouter/free", "studio/open:free"]);
    assert!(add(&s.cfg, &s.db, &s.account, "studio/paid").is_err());
    let fake = Fake::new(Ok(vec![]));
    assert!(check(&s.db, &fake, &s.account, "studio/paid").is_err());
    assert!(fake.asked.lock().unwrap().is_empty());
    assert_eq!(check(&s.db, &fake, &s.account, "studio/open:free").unwrap()["works"], true);
}

#[test]
fn a_catalogue_refresh_keeps_the_last_limit_until_a_model_answers() {
    let s = setup("studio/first");
    health::failed(&s.db, &s.account, "This account reached its limit. Try later.");
    s.refresh(Ok(vec![listed("studio/first", &[], 1.)]));
    assert_eq!(s.account().problem, "This account reached its limit.");
    assert_eq!(check(&s.db, &Fake::new(Ok(vec![])), &s.account, "studio/first").unwrap()["works"], true);
    assert!(s.account().problem.is_empty());
}

#[test]
fn a_menu_that_only_opens_starts_no_tool_that_nobody_used() {
    let account = |id: &str, found, stale| Account { id: id.into(), found, stale, can_refresh: true, state: "ready", ..Default::default() };
    let all = [account("host:codex", true, false), account("host:agy", false, true), account("shared:one", false, false)];
    assert_eq!(wanted(&all, None, true), ["host:agy"]);
    assert_eq!(wanted(&all, None, false), ["host:agy", "shared:one"]);
    assert_eq!(wanted(&all, Some("host:codex"), false), ["host:codex"]);
}

#[test]
fn installed_acp_programs_keep_their_own_models_for_work() {
    let s = setup("studio/first");
    let mut facts = s.facts();
    for program in eva_acp::Program::ALL {
        let id = program.id();
        facts.sign_in = json!({ (id): {
            "installed": true, "sign_in": "signed_in",
            "models": [{"id": "maker/big", "label": "Big", "efforts": []}]
        }});
        let account = facts.host_accounts().pop().unwrap();
        assert_eq!((account.engine, account.name.as_str()), (id, program.label()));
        assert!(!account.can_refresh && !account.can_add);
        let row = account.models.iter().find(|m| m.id == "maker/big").unwrap();
        let pick = choose_row(&s.db, "owner", &account.id, &row.id, "", row).unwrap();
        assert_eq!(pick.route.work.harness, id);
        assert_eq!(pick.work_fields(), ("default".into(), "maker/big".into()));
        assert!(takes(row, "high").is_err());
    }
}

#[test]
fn a_sign_in_that_eva_native_can_use_answers_there_and_not_in_its_own_program() {
    let s = setup("studio/first");
    let saved = format!("vp_{}", "8".repeat(32));
    let account = |native: bool, id: &str| {
        let models = json!([{"id": "demo-large", "efforts": ["low", "high"]}]);
        let mut facts = s.facts();
        facts.sign_in = json!({"codex": {"installed": true, "native": native, "sign_in": "signed_in", "models": models}});
        facts.vendor = vec![json!({"id": saved, "agent": "codex", "label": "Plan", "ready": true, "native": native, "model": ""})];
        facts.accounts().into_iter().find(|a| a.id == id).unwrap()
    };
    let route = |a: &Account| serde_json::to_value(a.models.iter().find(|m| m.id == "demo-large").unwrap().route.clone()).unwrap();
    crate::agent_profiles::seed_test(&s.db, &saved, "codex", "chatgpt", "sample");
    for (id, name) in [("host:codex", "codex"), (saved.as_str(), saved.as_str())] {
        let own = account(true, id);
        assert_eq!((own.engine, own.models[1].engines.as_slice()), ("harness", &["harness", "codex"][..]));
        assert_eq!(route(&own), json!({"engine": "harness", "profile": name, "model": "demo-large", "work":
            {"harness": "eva", "preset": format!("lane:{name}/demo-large"), "model_connection": "", "model": ""}}));
        // A chat or a session that a person fixed to Codex goes on with the same sign-in there.
        let codex = account(false, id);
        assert_eq!((codex.engine, route(&codex)["work"]["harness"].as_str()), ("codex", Some("codex")));
        assert_eq!(route(&codex), serde_json::to_value(&own.models[1].own).unwrap());
        assert!(codex.models[1].own.is_none());
        // As the default it is the lane that Eva Native looks for, with the chosen level.
        let row = own.models.iter().find(|m| m.id == "demo-large").unwrap();
        let pick = Pick { model: row.id.clone(), effort: "high".into(), route: row.route.clone().unwrap(), ..Default::default() };
        set_default(&s.cfg, &s.db, "owner", Place::All, pick).unwrap();
        let lane = format!("{name}/demo-large");
        assert_eq!(unnamed_choice(&s.db, ChatEngine::Harness, None, Some(&lane)).as_deref(), Some("thinking:high"));
        assert_eq!(unnamed_choice(&s.db, ChatEngine::Harness, None, Some("vertex-main")), None);
        assert_eq!(work_default(&s.db).unwrap().route.work.preset, format!("lane:{lane}"));
    }
}

#[test]
fn what_eva_learned_about_a_chatgpt_plan_fills_in_its_models() {
    let s = setup("studio/first");
    let account = |models: Value| {
        let mut facts = s.facts();
        facts.sign_in = json!({"codex": {"installed": true, "native": true, "sign_in": "signed_in", "models": models}});
        facts.accounts().into_iter().find(|a| a.id == "host:codex").unwrap()
    };
    let said = json!([{"id": "demo-2", "label": "Demo 2", "efforts": ["low"], "default_effort": "low"}]);
    assert_eq!(account(said.clone()).models[1].context, None);

    let file = s.db.data_dir().join("model-facts.json");
    let known = |context: u64, efforts: &[&str]| json!({"context": context, "images": true, "efforts": efforts, "default_effort": "high"});
    std::fs::write(&file, json!({"chatgpt": {"listed_at": 1, "models": {
        "": known(300_000, &["high", "xhigh"]), "demo-1": known(100_000, &["high"]), "demo-2": known(200_000, &["high"]),
    }}, "https://example.com": {"models": {"demo-3": {}}}}).to_string()).unwrap();
    let models = account(said).models;
    // What Codex says itself counts, and the file adds the rest.
    assert_eq!((models[1].efforts.as_slice(), models[1].default_effort.as_str()), (&["low".to_string()][..], "low"));
    assert_eq!((models[1].context, models[1].images), (Some(200_000), Some(true)));
    assert_eq!((models[0].context, models[0].efforts.len(), models[0].default_effort.as_str()), (Some(300_000), 2, "high"));
    // After a restart Codex has not said anything yet.
    let models = account(json!([])).models;
    assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["", "demo-2", "demo-1"]);

    std::fs::write(&file, "not a list").unwrap();
    assert_eq!(account(json!([])).models.len(), 1);
}

#[test]
fn the_omp_chat_default_is_the_saved_model_and_level_not_the_programs_startup_model() {
    let s = setup("studio/first");
    let model = |id: &str| eva_local::presets::OmpAvailableModel {
        provider: "demo".into(), id: id.into(), model: id.into(), selector: format!("demo/{id}"),
        name: id.into(), reasoning: true, thinking: vec!["medium".into(), "high".into()],
    };
    let caps = OmpCapabilities {
        installed: true, default_model: Some("demo/first".into()), default_thinking_level: Some("medium".into()),
        models: vec![model("first"), model("second")], ..Default::default()
    };
    let facts = Facts::read(&s.cfg, &s.db, (caps, false)).unwrap();
    let accounts = facts.accounts();
    let (_, row) = find(&accounts, "omp:demo", "demo/second").unwrap();
    let pick = choose_row(&s.db, "owner", "omp:demo", "demo/second", "high", row).unwrap();
    set_default(&s.cfg, &s.db, "owner", Place::Chat, pick).unwrap();
    let menu = view(&s.cfg, &s.db, &facts, None, None).unwrap();
    assert_eq!(menu["current"]["chat"]["model"], "demo/second");
    assert_eq!(menu["current"]["chat"]["effort"], "high");
    assert_eq!(menu["current"]["work"]["model"], "demo/first");
    assert_eq!(unnamed_choice(&s.db, ChatEngine::Omp, None, None).as_deref(), Some("demo/second:high"));
}

#[test]
fn omp_models_start_off_when_another_account_has_them() {
    let s = setup("studio/first");
    let model = |provider: &str, id: &str| eva_local::presets::OmpAvailableModel {
        provider: provider.into(), id: id.into(), model: id.into(), selector: format!("{provider}/{id}"),
        name: id.into(), reasoning: true, thinking: vec!["off".into(), "low".into(), "high".into()],
    };
    let caps = OmpCapabilities { installed: true,
        models: vec![model("openrouter", "studio/first"), model("github-copilot", "demo")], ..Default::default() };
    let facts = Facts::read(&s.cfg, &s.db, (caps, false)).unwrap();
    let accounts = facts.accounts();
    let of = |id: &str| accounts.iter().find(|a| a.id == id).unwrap();
    assert_eq!((of("omp:openrouter").on, of("omp:github-copilot").on), (0, 1));
    let signed_out = [Account { kind: "openrouter".into(), state: "sign_in", ..Default::default() }];
    let fallback = facts.omp_accounts(&signed_out);
    assert_eq!(fallback.iter().find(|a| a.id == "omp:openrouter").unwrap().on, 1,
        "a provider still asking for sign-in cannot replace a working OMP provider");
    let demo = &of("omp:github-copilot").models[0];
    assert_eq!(demo.efforts, ["off", "low", "high"]);
    let pick = Pick { effort: "high".into(), route: demo.route.clone().unwrap(), ..Default::default() };
    assert_eq!(chosen(&pick)["work"]["preset"], "github-copilot/demo:high");
}

/// OMP names a provider `llama.cpp`, and that server can stand anywhere. OMP does not tell where.
#[test]
fn a_model_of_omp_is_never_called_local_or_free_because_of_its_name() {
    let s = setup("studio/first");
    let model = |provider: &str| eva_local::presets::OmpAvailableModel {
        provider: provider.into(), id: "demo".into(), model: "demo".into(), selector: format!("{provider}/demo"),
        name: "demo".into(), reasoning: false, thinking: Vec::new(),
    };
    for provider in ["llama.cpp", "ollama", "lm-studio", "vllm", "local", "local-box"] {
        let caps = OmpCapabilities { installed: true, models: vec![model(provider)], ..Default::default() };
        let accounts = Facts::read(&s.cfg, &s.db, (caps, false)).unwrap().accounts();
        let omp = accounts.iter().find(|a| a.id == format!("omp:{provider}")).unwrap();
        assert!(!omp.local && !omp.models[0].free, "{provider}");
        assert_ne!(crate::model_catalog::classify_omp_provider(provider).0, crate::model_catalog::CATEGORY_LOCAL, "{provider}");
    }
}

#[test]
fn the_list_of_omp_stays_until_the_next_refresh() {
    let s = setup("studio/first");
    let not_asked = || (OmpCapabilities { installed: true, ..Default::default() }, true);
    let omp = |caps| -> Vec<Account> {
        Facts::read(&s.cfg, &s.db, caps).unwrap().accounts().into_iter().filter(|a| a.engine == "omp").collect()
    };
    assert_eq!(omp(not_asked())[0].state, "checking", "there is no list yet");
    let empty = omp((OmpCapabilities { installed: true, ..Default::default() }, false));
    assert_eq!(wanted(&empty, None, false), [OMP], "refresh must be able to recover from an empty list");
    assert!(!empty[0].problem.is_empty());
    let listed = Listed { id: "demo/one:free".into(), efforts: vec!["low".into()], ..Default::default() };
    save_answers(&s.db, vec![(OMP.into(), Ok(vec![listed]))]).unwrap();
    let kept = omp(not_asked());
    assert_eq!((kept.len(), kept[0].id.as_str(), kept[0].state, kept[0].stale), (1, "omp:demo", "ready", false));
    assert_eq!((kept[0].models[0].model.as_str(), &kept[0].models[0].efforts[..]), ("one:free", &["low".to_owned()][..]));
    assert!(kept[0].listed_at > 0);
    save_answers(&s.db, vec![(OMP.into(), Err(lists::NO_LIST))]).unwrap();
    assert_eq!(omp(not_asked())[0].problem, lists::NO_LIST);
    assert!(omp((OmpCapabilities::default(), false)).is_empty(), "OMP is not here any more");
}

#[test]
fn lists_keep_text_models_and_what_the_service_said() {
    let body = json!({"data": [
        {"id": "models/demo-large", "created": 1, "context_length": 4096},
        {"id": "demo-new", "created": 9, "display_name": "Demo New", "capabilities": {"vision": true, "function_calling": false}},
        {"id": "text-embedding-demo"}, {"id": "bad id"}, {"id": "demo-new"},
    ]});
    let models = lists::parse(&body).unwrap();
    assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["demo-new", "demo-large"]);
    assert_eq!((models[0].name.as_str(), models[0].images, models[0].tools), ("Demo New", Some(true), Some(false)));
    assert_eq!((models[1].context, models[1].tools), (Some(4096), None));
    assert!(lists::parse(&json!({"data":[]})).is_none());
}

#[test]
fn anthropic_is_asked_for_its_whole_list() {
    assert_eq!(lists::list_address("https://api.anthropic.com/v1"), "https://api.anthropic.com/v1/models?limit=1000");
    assert_eq!(lists::list_address("https://example.com/v1"), "https://example.com/v1/models");
}

#[test]
fn the_first_choice_from_openrouter_is_new_chat_models_of_known_makers() {
    let row = |id: &str, created: i64, out: &[&str]| json!({"id": id, "name": "Maker: Demo", "created": created,
        "architecture": {"output_modalities": out, "input_modalities": ["text"]}, "supported_parameters": ["tools"]});
    let body = json!({"data": [
        row("google/one", 1, &["text"]), row("google/two", 2, &["text"]), row("google/three", 3, &["text"]),
        row("google/paints", 9, &["image", "text"]), row("google/three:batch", 8, &["text"]), row("unknown/new", 9, &["text"]),
        row("unknown/gift:free", 4, &["text"]), row("openrouter/auto", 0, &["text", "image"]),
    ]});
    let models = lists::from_openrouter(crate::local::openrouter_catalog::parse(body.to_string().as_bytes()).unwrap());
    assert_eq!(models.len(), 8, "every one can be found");
    let first: Vec<_> = models.iter().filter(|m| m.suggested).map(|m| m.id.as_str()).collect();
    assert_eq!(first, ["unknown/gift:free", "google/three", "google/two", "openrouter/auto"]);
}

#[tokio::test]
async fn the_menu_answers_only_its_owner_and_never_shows_a_key_or_an_address() {
    let s = setup("studio/first");
    let mut cfg = s.cfg.clone();
    cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
    let app: Router = super::super::routes_with_db(Arc::new(cfg), s.db.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api/local/model-menu", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let status = |r: Result<ureq::Response, ureq::Error>| match r {
            Ok(r) => r.status(),
            Err(ureq::Error::Status(code, _)) => code,
            Err(e) => panic!("{e}"),
        };
        let mail = "cf-access-authenticated-user-email";
        assert_eq!(status(ureq::get(&url).call()), 403);
        assert_eq!(status(ureq::post(&url).send_string(r#"{"action":"clear_work"}"#)), 403);
        let menu = ureq::get(&url).set(mail, "owner@example.com").call().unwrap().into_string().unwrap();
        assert!(menu.contains("studio/first"));
        for private in ["fake-key-value", "openrouter.ai/api", "vault", "example-project"] {
            assert!(!menu.contains(private), "{private}");
        }
        let post = |body: &str| status(ureq::post(&url).set(mail, "owner@example.com").send_string(body));
        assert_eq!(post(r#"{"action":"show","account":"shared:nobody","on":true}"#), 404);
        assert_eq!(post(r#"{"action":"something"}"#), 400);
        assert_eq!(post(r#"{"action":"clear_work"}"#), 200);
    })
    .await
    .unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_level_of_a_local_model_can_be_chosen_before_anything_else_was_opened() {
    let serve = |app: Router| async move {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        (address, tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }))
    };
    let says = |body: Value| axum::routing::get(move || async move { ([("server", "llama.cpp")], Json(body)) });
    let (model_server, models) = serve(
        Router::new()
            .route("/v1/models", says(json!({"data": [{"id": "demo"}]})))
            .route("/props", says(json!({"chat_template_caps": {"supports_reasoning_effort": true}}))),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    let cfg: EvaConfig = toml::from_str(&format!(
        "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{model_server}/v1\"\nmodel = \"demo\"\n"
    ))
    .unwrap();
    let (eva, server) = serve(super::super::routes_with_db(Arc::new(cfg), db.clone())).await;
    let ask = r#"{"action":"default","place":"work","account":"local","model":"desk","effort":"low"}"#;
    let url = format!("{eva}/api/local/model-menu");
    let send_to = url.clone();
    let answer = tokio::task::spawn_blocking(move || match ureq::post(&send_to).send_string(ask) {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r.into_string().unwrap(),
        Err(e) => panic!("{e}"),
    });
    let answer = answer.await.unwrap();
    assert_eq!(work_default(&db).map(|p| p.effort).as_deref(), Some("low"), "{answer}");
    let menu = tokio::task::spawn_blocking(move || {
        let wire = ureq::get(&url).call().unwrap().into_string().unwrap();
        serde_json::from_str::<Value>(&wire).unwrap()
    }).await.unwrap();
    let local = menu["accounts"].as_array().unwrap().iter().find(|a| a["id"] == "local").unwrap();
    assert_eq!(local["models"][0]["default_effort"], "high");
    assert_eq!(menu["current"]["work"]["effort"], "low");
    server.abort();
    models.abort();
}

#[test]
fn menu_local_flag_and_this_computer_wording_follow_address_place() {
    let mut s = setup("studio/first");
    s.cfg.lanes.push(toml::from_str(
        "id = \"loopback-llm\"\nlabel = \"Loopback\"\nkind = \"openai\"\nbase_url = \"http://127.0.0.1:8080/v1\"\nmodel = \"m1\"",
    ).unwrap());
    s.cfg.lanes.push(toml::from_str(
        "id = \"lan-llm\"\nlabel = \"GPU Box\"\nkind = \"openai\"\nbase_url = \"http://gpu-box.local:8080/v1\"\nmodel = \"m2\"",
    ).unwrap());
    s.cfg.lanes.push(toml::from_str(
        "id = \"remote-custom\"\nlabel = \"Custom Cloud\"\nkind = \"openai\"\nbase_url = \"https://models.example.com/v1\"\nmodel = \"m3\"",
    ).unwrap());
    let accounts = s.facts().accounts();

    let here = accounts.iter().find(|a| a.id == THIS_COMPUTER).expect("loopback account");
    assert!(here.local && here.kind == "local");
    assert_eq!(here.name, "This computer");
    assert_eq!(here.kind_label, "Models on this computer");
    assert_eq!(here.models.len(), 1);
    assert_eq!(here.models[0].id, "loopback-llm");

    let lan = accounts.iter().find(|a| a.id == "lane:lan-llm").expect("home network account");
    assert!(lan.local && lan.kind == "local");
    assert_eq!(lan.name, "GPU Box");
    assert!(!lan.kind_label.to_lowercase().contains("this computer"), "{}", lan.kind_label);

    let remote = accounts.iter().find(|a| a.id == "lane:remote-custom").expect("remote custom account");
    assert!(!remote.local && remote.kind == "api");
    assert!(!remote.kind_label.to_lowercase().contains("this computer"), "{}", remote.kind_label);
    assert!(!remote.models[0].free);

    // eva_router::is_own_server stays unchanged for effort detection.
    assert!(eva_router::is_own_server("https://models.example.com/v1"));
}

#[test]
fn openrouter_nitro_search_is_temporary_capped_and_account_specific() {
    let base = "demo/demo-v4.1-flash-1214";
    let exact = "demo/demo-v4.1-flash-1214:nitro";
    let s = setup(base);
    let second = new_openrouter_sign_in("Second".into(), base.into(), "auto".into());
    shared::save_reviewed_provider(&s.db, "owner", &second, "fake-second", false, false, None).unwrap();
    let mut list = vec![
        listed(base, &["low", "high"], 1.),
        listed("demo/zero", &[], 0.),
        listed("demo/actual", &["low"], 1.),
        Listed { name: "Quick".into(), ..listed("demo/actual:nitro", &["high"], 2.) },
    ];
    list.extend((0..100).map(|n| listed(&format!("demo/chat-{n}"), &[], 1.)));
    s.refresh(Ok(list));
    store::star(&s.db.open_conn().unwrap(), &s.account, base, true).unwrap();
    store::level(&s.db.open_conn().unwrap(), &s.account, base, "high").unwrap();
    let search = |account: Option<&str>, words: &str| {
        view(&s.cfg, &s.db, &s.facts(), account, Some(words)).unwrap()["accounts"].clone()
    };
    assert_eq!(search(None, "flash"), json!([]));
    let found = search(None, exact);
    assert_eq!(found.as_array().unwrap().len(), 2);
    let first = &search(Some(&s.account), "OPENROUTER flash :NITRO")[0];
    assert_eq!(first["id"], s.account);
    let row = &first["models"][0];
    assert_eq!(row["id"], exact);
    assert_eq!(row["model"], exact);
    assert_eq!(row["efforts"], json!(["low", "high"]));
    assert_eq!(row["tools"], true);
    assert!(row["route"].is_null() && row["price"].is_null());
    assert_eq!(row["free"], false);
    assert_eq!(row["favourite"], false);
    assert_eq!(row["effort"], "");
    assert_eq!(search(None, "chat- :nitro")[0]["models"].as_array().unwrap().len(), FOUND);
    assert_eq!(search(None, "zero:nitro"), json!([]));
    assert!(choose(&s.cfg, &s.db, "owner", &s.account, "demo/zero:nitro", "").is_err());

    // Prefer a real listed model to a derived one, even if its levels differ.
    let actual = &search(None, "actual:nitro")[0]["models"];
    assert_eq!(actual.as_array().unwrap().len(), 1);
    assert_eq!(actual[0]["name"], "Quick :nitro");
    assert_eq!(actual[0]["efforts"], json!(["high"]));
    assert!(actual[0]["price"].is_null());
    s.show(&["demo/actual:nitro"], true);
    assert_eq!(search(None, "actual:nitro")[0]["models"][0]["name"], "Quick :nitro");

    // Browsing never adds a provider. Choosing a route only affects that account.
    assert_eq!(shareable_providers(&s.db).len(), 2);
    assert!(!s.account().models.iter().any(|m| m.id == exact));
    let pick = choose(&s.cfg, &s.db, "owner", &s.account, exact, "high").unwrap();
    assert_eq!(pick.account, s.account);
    assert_eq!(search(None, exact)[0]["id"], second.connection_id());
    assert_eq!(search(Some(&s.account), exact), json!([]));
}

#[test]
fn openrouter_nitro_requires_canonical_paid_non_managed_account_and_known_chat_colon_free_base() {
    let s = setup("openrouter/auto");
    s.refresh(Ok(vec![
        listed("demo/demo-v4.1-flash-1214", &["low", "high"], 0.5),
        listed("demo/demo-free:free", &[], 0.0),
        listed("demo/text-embedding-3", &[], 0.1),
        listed("openrouter/free", &[], 0.0),
    ]));

    // Ordinary menu list does not duplicate models with :nitro variants, and exposes can_nitro on paid account.
    let acct = s.account();
    assert!(acct.can_nitro);
    assert!(!acct.models.iter().any(|m| m.id.ends_with(":nitro")));

    // Choosing exact :nitro on a known chat-capable colon-free base succeeds, preserves vendor + suffix, and honors base efforts.
    let pick = choose(&s.cfg, &s.db, "owner", &s.account, "demo/demo-v4.1-flash-1214:nitro", "high").unwrap();
    assert_eq!(pick.model, "demo/demo-v4.1-flash-1214:nitro");
    assert_eq!(chosen(&pick)["chat_model"], "thinking:high");
    assert!(choose(&s.cfg, &s.db, "owner", &s.account, "demo/demo-v4.1-flash-1214:nitro", "max").is_err());

    // Saved provider record preserves full vendor + :nitro ID and is reused on subsequent choose.
    let saved = shareable_providers(&s.db)
        .into_iter()
        .find(|p| p.connection_id() == pick.route.profile)
        .expect("saved child nitro provider");
    assert_eq!(saved.model, "demo/demo-v4.1-flash-1214:nitro");
    assert_eq!(saved.base_url, crate::model_connections::ENDPOINT);
    let again = choose(&s.cfg, &s.db, "owner", &s.account, "demo/demo-v4.1-flash-1214:nitro", "").unwrap();
    assert_eq!(again.route, pick.route);

    // Reloaded menu row for saved :nitro keeps :nitro ID, inherits base efforts, is never marked free, and omits misleading base price.
    let saved_row = s
        .account()
        .models
        .into_iter()
        .find(|m| m.id == "demo/demo-v4.1-flash-1214:nitro")
        .expect("saved nitro row");
    assert!(!saved_row.free);
    assert!(saved_row.price.is_none());
    assert_eq!(saved_row.efforts, ["low", "high"]);

    // Reject concatenated variants, arbitrary suffixes, unknown bases, non-chat models, free router, and custom typed models.
    add(&s.cfg, &s.db, &s.account, "demo/custom-only").unwrap();
    for bad in [
        "demo/demo-v4.1-flash-1214:free:nitro",
        "demo/demo-v4.1-flash-1214:nitro:nitro",
        "demo/demo-v4.1-flash-1214:exacto:nitro",
        "demo/demo-free:free:nitro",
        "demo/demo-v4.1-flash-1214:floor",
        "demo/demo-v4.1-flash-1214:online",
        "demo/demo-v4.1-flash-1214:exacto",
        "demo/unknown-model:nitro",
        "demo/text-embedding-3:nitro",
        "demo/custom-only:nitro",
        "openrouter/free:nitro",
        "demo-v4.1-flash-1214:nitro",
    ] {
        assert!(choose(&s.cfg, &s.db, "owner", &s.account, bad, "").is_err(), "expected rejection for {bad}");
    }

    // Non-canonical host labeled "OpenRouter" is never eligible for :nitro.
    let proxy = SharedProviderRecord {
        account_id: None,
        id: "openrouter-proxy-demo".into(),
        label: "OpenRouter".into(),
        provider: "openai_compat".into(),
        base_url: "https://proxy.example.com/v1".into(),
        model: "demo/demo-v4.1-flash-1214".into(),
        reasoning_effort: "auto".into(),
        vault_slot: "lane:openrouter-proxy-demo".into(),
        keyless: false,
        enabled: true,
        created_at: "2026-01-01T00:00:00Z".into(),
    };
    shared::save_reviewed_provider(&s.db, "owner", &proxy, "fake-key-proxy", false, false, None).unwrap();
    let proxy_id = proxy.connection_id();
    let proxy_acct = s.facts().accounts().into_iter().find(|a| a.id == proxy_id).unwrap();
    assert!(!proxy_acct.can_nitro);
    assert!(switched_off(vec![proxy_acct], "nitro").is_empty());
    assert!(choose(&s.cfg, &s.db, "owner", &proxy_id, "demo/demo-v4.1-flash-1214:nitro", "").is_err());

    // Canonical host helper rejects spoofed hosts, schemes, ports, paths, queries and credentials.
    assert!(is_canonical_openrouter_host("https://openrouter.ai/api/v1"));
    assert!(is_canonical_openrouter_host("https://openrouter.ai/api/v1/"));
    for bad_host in [
        "http://openrouter.ai/api/v1",
        "https://openrouter.ai.example.com/api/v1",
        "https://evil-openrouter.ai/api/v1",
        "https://openrouter.ai:8443/api/v1",
        "https://user@openrouter.ai/api/v1",
        "https://openrouter.ai/api/v2",
        "https://openrouter.ai/api/v1?x=1",
    ] {
        assert!(!is_canonical_openrouter_host(bad_host), "expected non-canonical {bad_host}");
    }

    // Free-only OpenRouter account cannot choose paid :nitro variants.
    let free = setup("openrouter/free");
    free.refresh(Ok(vec![
        listed("demo/demo-v4.1-flash-1214", &[], 0.5),
        listed("demo/demo-free:free", &[], 0.0),
        listed("demo/listed:nitro", &[], 0.),
    ]));
    assert!(!free.account().can_nitro);
    assert!(!free.ids(true).iter().any(|id| id.ends_with(":nitro")));
    assert!(switched_off(vec![free.account()], ":nitro").is_empty());
    assert!(choose(&free.cfg, &free.db, "owner", &free.account, "demo/demo-v4.1-flash-1214:nitro", "").is_err());

    // Managed mc_* OpenRouter Free account cannot choose paid :nitro variants.
    let mc_id = "mc_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let conn = s.db.open_conn().unwrap();
    crate::model_connections::init(&conn).unwrap();
    conn.execute("INSERT INTO model_connections(id,label) VALUES(?1,?2)", [mc_id, "Managed Free"]).unwrap();
    let mc_acct = s.facts().accounts().into_iter().find(|a| a.id == mc_id).unwrap();
    assert!(!mc_acct.can_nitro);
    assert!(switched_off(vec![mc_acct], ":nitro").is_empty());
    assert!(choose(&s.cfg, &s.db, "owner", mc_id, "openrouter/free:nitro", "").is_err());
    assert!(choose(&s.cfg, &s.db, "owner", mc_id, "demo/demo-v4.1-flash-1214:nitro", "").is_err());
}

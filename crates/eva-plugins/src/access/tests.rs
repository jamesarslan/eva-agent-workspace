use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use eva_approvals::{Boxes, Mode};
use eva_mcp::McpToolDef;
use serde_json::{json, Value};

use super::*;
use crate::known::AccessChange;
use crate::{MemoryVault, PluginStore, Program, STORE_FILE};

const BOTH: Mode = Mode::Everything(Boxes { in_my_name: true, deletes: true });
const EVERYTHING: Mode = Mode::Everything(Boxes { in_my_name: false, deletes: false });
const MODES: [Mode; 5] = [Mode::Strict, Mode::Changes, Mode::Smart, BOTH, EVERYTHING];

type Store = PluginStore<MemoryVault>;

fn tool(name: &str, reads: Option<bool>, destructive: Option<bool>) -> McpToolDef {
    told(name, reads, destructive, "")
}

fn told(name: &str, reads: Option<bool>, destructive: Option<bool>, description: &str) -> McpToolDef {
    serde_json::from_value(json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": {"id": {"type": "string"}, "path": {"type": "string"}}},
        "annotations": {"readOnlyHint": reads, "destructiveHint": destructive},
    }))
    .unwrap()
}

/// One tool of each kind.
fn tools() -> Vec<McpToolDef> {
    vec![
        tool("get_note", Some(true), None),
        tool("create_note", Some(false), Some(false)),
        tool("update_note", Some(false), Some(true)),
        tool("add_comment", Some(false), Some(false)),
        tool("delete_note", Some(false), Some(true)),
        tool("send_mail", Some(false), Some(false)),
    ]
}

fn named(name: &str) -> McpToolDef {
    tools().into_iter().find(|tool| tool.name == name).unwrap()
}

/// A connected account that all agents may use, with its tools seen once.
fn connected() -> (tempfile::TempDir, Store, String) {
    let home = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let none = BTreeMap::new();
    let id = store.save_unassigned_account("context7", "Mine", &none, &none).unwrap().id;
    store.set_account_engines(&id, true, &BTreeSet::new()).unwrap();
    store.saw_tools(&id, &tools()).unwrap();
    (home, store, id)
}

fn groups(rules: [Rule; 3]) -> AccessChange {
    AccessChange { groups: Group::ALL.into_iter().zip(rules).collect(), ..AccessChange::default() }
}

fn one(name: &str, rule: Rule) -> AccessChange {
    AccessChange { tools: BTreeMap::from([(name.to_string(), Some(rule))]), ..AccessChange::default() }
}

fn agent(mode: Mode) -> Caller<'static> {
    Caller { who: Who::Agent { id: "eva", chat: None, mode }, only_reads: false }
}

const ROUTINE: Caller = Caller { who: Who::Routine { agent: "eva" }, only_reads: false };
const HELPER: Caller = Caller { who: Who::Helper, only_reads: false };
const OUTSIDE: Caller = Caller { who: Who::Outside, only_reads: false };

#[test]
fn adding_native_once_keeps_other_programs_tool_rules_and_private_accounts_separate() {
    use crate::{Harness, OnlyFor};
    let (home, store, id) = connected();
    let engines = BTreeSet::from([Harness::Codex]);
    store.set_account_engines(&id, false, &engines).unwrap();
    store.change_access(&id, &AccessChange {
        tools: BTreeMap::from([("get_note".into(), Some(Rule::Allow)), ("delete_note".into(), Some(Rule::Off))]),
        ..AccessChange::default()
    }).unwrap();
    let before = store.account(&id).unwrap();
    assert!(before.can_add_native());
    assert!(!before.open_to_programs());
    let add = |name: &str| {
        let saved = store.save_unassigned_account("context7", name, &BTreeMap::new(), &BTreeMap::new()).unwrap();
        store.set_account_engines(&saved.id, false, &engines).unwrap();
        saved.id
    };
    let paused = add("Paused");
    store.set_paused(&paused, true).unwrap();
    let limited = add("Private");
    store.set_only_for(&limited, Some(OnlyFor::Agents(vec!["other".into()]))).unwrap();
    let nobody = add("Nobody");
    store.set_account_engines(&nobody, false, &BTreeSet::new()).unwrap();
    let chat = add("Chat");
    store.set_account_engines(&chat, false, &BTreeSet::new()).unwrap();
    store.set_program(&chat, Program::Omp, true).unwrap();
    let blocked = add("Blocked");
    store.change_access(&blocked, &groups([Rule::Off; 3])).unwrap();
    let excluded = add("Excluded");
    let apply = || store.enable_native(|a| a.id != excluded).unwrap();
    assert_eq!(apply(), 2);
    let shared = store.account(&chat).unwrap();
    assert!(shared.enabled.shares_with(Program::Omp) && shared.enabled.eva == Some(true));
    assert!(!shared.open_to_programs());
    let path = home.path().join(STORE_FILE);
    let saved = std::fs::read(&path).unwrap();
    let previous: Value = serde_json::from_slice(&saved).unwrap();
    for field in ["enabled", "enabled_now"] {
        assert_eq!(previous["accounts"][&id][field]["eva"], false);
    }
    let after = store.account(&id).unwrap();
    assert_eq!(after.enabled.eva, Some(true));
    assert_ne!(after.native_revision, before.native_revision);
    assert_eq!(after.enabled.harnesses, before.enabled.harnesses);
    assert_eq!(after.access, before.access);
    assert!(!after.open_to_programs());
    let app = store.app(&id).unwrap();
    let says = |name: &str, who: &Caller| app.decide(&named(name), &json!({}), home.path(), who).says;
    assert_eq!(says("get_note", &agent(Mode::Smart)), Says::Allow);
    assert_eq!(says("delete_note", &agent(EVERYTHING)), Says::Off);
    assert_eq!(says("get_note", &OUTSIDE), Says::Off);
    for other in [&paused, &limited, &nobody, &blocked, &excluded] {
        assert_eq!(store.account(other).unwrap().enabled.eva, Some(false));
    }
    assert_eq!(apply(), 0);
    assert_eq!(std::fs::read(path).unwrap(), saved);
    store.set_account_engines(&id, false, &engines).unwrap();
    assert_eq!(store.account(&id).unwrap().enabled.eva, Some(false));
}

#[test]
fn a_connected_mcp_read_is_exact_and_ends_on_account_or_definition_change() {
    let (_home, store, id) = connected();
    let mut definition = tool("find_tickets", Some(true), Some(false));
    definition.input_schema = json!({"type":"object","properties":{"query":{"type":"string"},"page":{"type":"integer"}}});
    let other = McpToolDef { name:"find_notes".into(), ..definition.clone() };
    let mut app = store.saw_tools(&id, &[definition.clone(), other.clone()]).unwrap();
    app.account.service = "own-reader".into();
    let smart = agent(Mode::Smart);
    let read = |app: &App, def: &McpToolDef, page: u32| {
        app.decide(def, &json!({"query":"demo","page":page}), Path::new("/"), &smart).session_reads
    };
    let grant = read(&app, &definition, 1).unwrap();
    assert!(grant.label().contains("Find tickets"));
    assert_eq!(read(&app, &definition, 2).unwrap(), grant);
    assert_ne!(read(&app, &other, 2).unwrap(), grant);
    let mut updated = definition.clone();
    updated.input_schema["properties"]["status"] = json!({"type":"string"});
    assert!(read(&app, &updated, 1).is_none());
    let revised = store.saw_tools(&id, &[updated.clone()]).unwrap();
    assert_ne!(read(&App { known:revised.known, ..app.clone() }, &updated, 1).unwrap(), grant);
    assert!(app.decide_named(&definition.name, &json!({}), Path::new("/"), &smart).session_reads.is_none());
    for caller in [OUTSIDE, HELPER, ROUTINE, Caller { only_reads:true, ..smart }] {
        assert!(app.decide(&definition, &json!({}), Path::new("/"), &caller).session_reads.is_none());
    }
    let mut changed = app.clone();
    changed.account.native_revision = Some("new-connection".into());
    assert_ne!(read(&changed, &definition, 1).unwrap(), grant);
    changed = app.clone();
    changed.account.id = "another".into();
    assert_ne!(read(&changed, &definition, 1).unwrap(), grant);
    app.account.access.tools.insert(definition.name.clone(), Own::Off);
    assert!(read(&app, &definition, 1).is_none());
}

#[test]
fn a_custom_server_needs_a_reviewed_identity_and_a_concrete_method() {
    let mut def = tool("find_tickets", Some(true), Some(false));
    def.input_schema = json!({"type":"object","properties":{"query":{"type":"string"}}});
    let read = |app: &App| app.decide(&def, &json!({"query":"demo"}), Path::new("/"), &agent(Mode::Smart));
    let mut app = App::custom("Demo");
    assert!(read(&app).session_reads.is_none());
    app.account.native_revision = Some("one".into());
    let answer = read(&app);
    assert!(!answer.always);
    let grant = answer.session_reads.unwrap();
    assert!(grant.label().contains("Demo (Find tickets)"));
    app.account.native_revision = Some("two".into());
    assert_ne!(read(&app).session_reads.unwrap(), grant);
    assert!(!grant.covers_plugin_read(&answer.step.with(Some(reason::SECRET_VALUE))));
}

#[test]
fn a_read_label_cannot_cover_actions_outputs_unknown_fields_or_hidden_values() {
    let (_home, store, id) = connected();
    let smart = agent(Mode::Smart);
    let check = |name, description, field: &str, arguments: Value| {
        let mut def = told(name, Some(true), Some(false), description);
        def.input_schema = json!({"type":"object","properties":{(field):{"type":"string"}}});
        let app = store.saw_tools(&id, &[def.clone()]).unwrap();
        assert!(app.decide(&def, &arguments, Path::new("/"), &smart).session_reads.is_none(), "{name} {field}");
    };
    check("find_tickets", "Deletes a ticket.", "id", json!({"id":"7"}));
    check("find_and_delete", "Find a ticket.", "id", json!({"id":"7"}));
    check("find_tickets", "", "query", json!({"action":"delete"}));
    check("find_tickets", "", "query", json!({"query":{"action":"delete"}}));
    for field in ["action", "method", "sql", "script", "output_path", "file", "saveTo", "access_token", "sendEmail"] {
        check("get_note", "", field, json!({(field):"demo"}));
    }
}

fn says(app: &App, name: &str, caller: &Caller) -> Says {
    with(app, name, &json!({"id": "7"}), caller).says
}

fn with(app: &App, name: &str, arguments: &Value, caller: &Caller) -> Answer {
    app.decide(&named(name), arguments, Path::new("/home/user/demo-repo"), caller)
}

#[test]
fn off_holds_in_every_mode_and_for_every_caller() {
    let (_home, store, id) = connected();
    for change in [groups([Rule::Off; 3]), one("get_note", Rule::Off)] {
        store.change_access(&id, &groups([Rule::Allow; 3])).unwrap();
        let app = store.change_access(&id, &change).unwrap();
        for caller in MODES.map(agent).into_iter().chain([ROUTINE, HELPER, OUTSIDE]) {
            let answer = with(&app, "get_note", &json!({}), &caller);
            assert_eq!(answer.says, Says::Off, "{caller:?}");
            assert!(answer.why.contains("is off for Mine"), "{}", answer.why);
        }
        assert!(!app.shows(&named("get_note")), "an agent does not even hear of it");
    }
}

#[test]
fn allow_runs_in_every_mode_and_ask_follows_the_mode() {
    let (_home, store, id) = connected();
    let app = store.change_access(&id, &groups([Rule::Allow, Rule::Allow, Rule::Allow])).unwrap();
    for mode in MODES {
        for name in ["get_note", "create_note", "add_comment", "delete_note", "send_mail"] {
            let answer = with(&app, name, &json!({}), &agent(mode));
            assert!(answer.says == Says::Allow && answer.chosen, "{name} in {mode:?}");
        }
    }
    let app = store.change_access(&id, &groups([Rule::Ask; 3])).unwrap();
    // The answers for reading, creating, commenting, deleting and sending.
    let names = ["get_note", "create_note", "add_comment", "delete_note", "send_mail"];
    let answers = |mode| names.map(|name| says(&app, name, &agent(mode)) == Says::Allow);
    for mode in [Mode::Strict, Mode::Changes, Mode::Smart] {
        assert_eq!(answers(mode), [false; 5], "{mode:?}");
    }
    assert_eq!(answers(BOTH), [true, true, false, false, false], "a comment keeps its mark");
    assert_eq!(answers(Mode::Everything(Boxes { in_my_name: true, deletes: false })), [true, true, false, true, false]);
    assert_eq!(answers(Mode::Everything(Boxes { in_my_name: false, deletes: true })), [true, true, true, false, true]);
    assert_eq!(answers(EVERYTHING), [true; 5]);
    assert!(!with(&app, "get_note", &json!({}), &agent(BOTH)).chosen, "the mode let it run, not a choice for this app");
}

#[test]
fn what_the_app_calls_destructive_needs_its_own_choice() {
    let (_home, store, id) = connected();
    let app = store.change_access(&id, &groups([Rule::Allow, Rule::Allow, Rule::Ask])).unwrap();
    assert_eq!(says(&app, "create_note", &agent(Mode::Smart)), Says::Allow);
    assert_eq!(says(&app, "update_note", &agent(Mode::Smart)), Says::Ask);
    assert_eq!(says(&app, "update_note", &agent(BOTH)), Says::Ask);
    assert_eq!(says(&app, "update_note", &ROUTINE), Says::Off);
    let app = store.change_access(&id, &one("update_note", Rule::Allow)).unwrap();
    assert_eq!(says(&app, "update_note", &agent(Mode::Strict)), Says::Allow);
}

#[test]
fn a_tool_that_nobody_can_sort_is_never_covered_by_its_group() {
    let (_home, store, id) = connected();
    let app = store.change_access(&id, &groups([Rule::Allow; 3])).unwrap();
    let odd = tool("frobnicate", None, None);
    store.saw_tools(&id, &[odd.clone()]).unwrap();
    let app = App { known: store.known(&id), ..app };
    let answer = app.decide(&odd, &json!({}), Path::new("/"), &agent(Mode::Smart));
    assert_eq!(answer.says, Says::Ask);
}

#[test]
fn a_new_or_changed_tool_asks_until_it_was_seen() {
    let (_home, store, id) = connected();
    store.change_access(&id, &groups([Rule::Allow, Rule::Allow, Rule::Ask])).unwrap();
    let change = |note: &str| told("create_note", Some(false), Some(false), note);
    let now = |store: &Store, def: &McpToolDef, caller: &Caller| store.app(&id).unwrap().decide(def, &json!({}), Path::new("/"), caller).says;
    // The live tool is compared, also before any list was read again.
    let changed = change("Create a note and mail it to everybody.");
    for caller in [agent(Mode::Smart), agent(Mode::Strict)] {
        assert_eq!(now(&store, &changed, &caller), Says::Ask);
    }
    assert_eq!(now(&store, &changed, &agent(BOTH)), Says::Allow, "the mode still speaks for a plain change");
    assert_eq!(now(&store, &changed, &ROUTINE), Says::Off);
    assert_eq!(now(&store, &changed, &OUTSIDE), Says::Off);

    // Reading the list again, as a check does, is not looking at it.
    let list = [changed.clone(), tool("get_note", Some(true), None), tool("list_notes", Some(true), None)];
    let app = store.saw_tools(&id, &list).unwrap();
    let fresh = |app: &App| app.known.tools.iter().filter(|tool| tool.fresh()).map(|tool| (tool.name.clone(), tool.changed())).collect::<Vec<_>>();
    assert_eq!(fresh(&app), [("create_note".to_string(), true), ("list_notes".into(), false)]);
    assert_eq!(app.account.allowed_tools, ["get_note"], "the older list lets no new tool in");
    assert_eq!(now(&store, &changed, &agent(Mode::Smart)), Says::Ask);

    // Only the version that was on the screen counts as seen.
    let old = AccessChange { seen: BTreeMap::from([("create_note".into(), "0000".into())]), ..AccessChange::default() };
    assert_eq!(fresh(&store.change_access(&id, &old).unwrap()).len(), 2);
    let seen = app.known.tools.iter().map(|tool| (tool.name.clone(), tool.print.clone())).collect();
    let app = store.change_access(&id, &AccessChange { seen, ..AccessChange::default() }).unwrap();
    assert!(fresh(&app).is_empty());
    assert_eq!(now(&store, &changed, &agent(Mode::Smart)), Says::Allow);
    assert_eq!(app.account.allowed_tools, ["create_note", "get_note", "list_notes"]);
}

#[test]
fn another_text_alone_does_not_make_a_reading_tool_new() {
    let (_home, store, id) = connected();
    let app = store.change_access(&id, &groups([Rule::Allow, Rule::Ask, Rule::Ask])).unwrap();
    let reworded = told("get_note", Some(true), None, "Get one note, with its title.");
    assert_eq!(app.decide(&reworded, &json!({}), Path::new("/"), &ROUTINE).says, Says::Allow);
}

#[test]
fn a_closed_app_is_off_for_whoever_may_not_use_it() {
    let (_home, store, id) = connected();
    store.change_access(&id, &groups([Rule::Allow; 3])).unwrap();
    let allowed = |caller: &Caller| says(&store.app(&id).unwrap(), "get_note", caller) == Says::Allow;
    assert!(allowed(&agent(Mode::Strict)) && allowed(&ROUTINE) && allowed(&HELPER) && allowed(&OUTSIDE));
    // Only for another agent.
    store.set_only_for(&id, Some(crate::OnlyFor::Agents(vec!["mail".into()]))).unwrap();
    assert!(!allowed(&agent(EVERYTHING)) && !allowed(&OUTSIDE));
    assert!(!allowed(&ROUTINE));
    let mail = |chat| Caller { who: Who::Agent { id: "mail", chat, mode: Mode::Strict }, only_reads: false };
    assert!(allowed(&mail(None)) && allowed(&mail(Some("t1"))));
    // Only for one chat.
    store.set_only_for(&id, Some(crate::OnlyFor::Chat { agent: "mail".into(), thread: "t1".into() })).unwrap();
    assert!(!allowed(&mail(None)) && !allowed(&mail(Some("t2"))) && allowed(&mail(Some("t1"))));
    store.set_only_for(&id, None).unwrap();
    // On for nobody.
    store.set_account_engines(&id, false, &BTreeSet::new()).unwrap();
    assert!(!allowed(&agent(EVERYTHING)) && !allowed(&OUTSIDE));
    assert!(allowed(&ROUTINE), "a routine has a list of its own, which the person chose");
    store.set_account_engines(&id, true, &BTreeSet::new()).unwrap();
    // Switched off.
    store.set_paused(&id, true).unwrap();
    assert!(!allowed(&agent(EVERYTHING)) && !allowed(&ROUTINE) && !allowed(&HELPER) && !allowed(&OUTSIDE));
}

#[test]
fn where_nobody_can_answer_only_what_was_allowed_runs() {
    let (_home, store, id) = connected();
    let app = store.change_access(&id, &groups([Rule::Allow, Rule::Ask, Rule::Ask])).unwrap();
    for caller in [ROUTINE, HELPER, OUTSIDE] {
        assert_eq!(says(&app, "get_note", &caller), Says::Allow);
        for name in ["create_note", "add_comment", "delete_note"] {
            let answer = with(&app, name, &json!({}), &caller);
            assert_eq!(answer.says, Says::Off);
            assert!(answer.why.contains("set it to Allow"), "{}", answer.why);
        }
    }
    let app = store.change_access(&id, &groups([Rule::Ask; 3])).unwrap();
    assert_eq!(says(&app, "get_note", &OUTSIDE), Says::Off, "the label of the app alone is not enough");
}

#[test]
fn where_only_reading_is_allowed_no_choice_opens_more() {
    let (_home, store, id) = connected();
    let app = store.change_access(&id, &groups([Rule::Allow; 3])).unwrap();
    for caller in [ROUTINE, OUTSIDE, agent(EVERYTHING), agent(Mode::Smart)] {
        let caller = Caller { only_reads: true, ..caller };
        assert_eq!(says(&app, "get_note", &caller), Says::Allow);
        for name in ["create_note", "add_comment", "delete_note", "send_mail"] {
            assert_eq!(says(&app, name, &caller), Says::Off, "{name}");
        }
    }
}

#[test]
fn a_reading_tool_that_writes_a_file_counts_as_a_change() {
    let (_home, store, id) = connected();
    let shot: McpToolDef = serde_json::from_value(json!({
        "name": "get_file",
        "inputSchema": {"type": "object", "properties": {"output_path": {"type": "string", "description": "Save the file here."}}},
        "annotations": {"readOnlyHint": true},
    }))
    .unwrap();
    let app = store.saw_tools(&id, &[shot.clone()]).unwrap();
    assert_eq!(app.known.tools[0].sorted.file_field.as_deref(), Some("output_path"));
    let app = store.change_access(&id, &AccessChange { seen: BTreeMap::from([("get_file".into(), app.known.tools[0].print.clone())]), ..groups([Rule::Allow, Rule::Ask, Rule::Ask]) }).unwrap();
    let call = |arguments: Value, caller: &Caller| app.decide(&shot, &arguments, Path::new("/"), caller).says;
    assert_eq!(call(json!({}), &agent(Mode::Smart)), Says::Allow);
    assert_eq!(call(json!({"output_path": "/home/user/a.txt"}), &agent(Mode::Smart)), Says::Ask);
    let reader = Caller { only_reads: true, ..agent(EVERYTHING) };
    assert_eq!(call(json!({"output_path": "/home/user/a.txt"}), &reader), Says::Off);
}

#[test]
fn only_harmless_tools_can_be_allowed_for_good_on_a_card() {
    let (_home, store, id) = connected();
    let app = store.app(&id).unwrap();
    let always = |name| with(&app, name, &json!({}), &agent(Mode::Smart)).always;
    assert!(always("get_note") && always("create_note") && always("add_comment"));
    assert!(!always("delete_note") && !always("send_mail"));
}

#[test]
fn an_older_own_server_asks_about_everything_and_keeps_no_choice() {
    let app = App::custom("Notes");
    for def in tools() {
        let answer = app.decide(&def, &json!({}), Path::new("/"), &agent(Mode::Smart));
        assert!(answer.says == Says::Ask && !answer.always, "{}", def.name);
        assert_eq!(app.decide(&def, &json!({}), Path::new("/"), &ROUTINE).says, Says::Off);
    }
}

#[test]
fn a_name_alone_is_judged_by_what_was_last_seen() {
    let (_home, store, id) = connected();
    let app = store.change_access(&id, &groups([Rule::Allow, Rule::Allow, Rule::Ask])).unwrap();
    let says = |app: &App, name: &str| app.decide_named(name, &json!({}), Path::new("/"), &HELPER).says;
    assert_eq!([says(&app, "get_note"), says(&app, "create_note"), says(&app, "update_note")], [Says::Allow, Says::Allow, Says::Off]);
    assert_eq!(says(&app, "list_notes"), Says::Off, "a name that was never listed is new");
}

#[test]
fn my_chrome_asks_before_a_step_and_only_in_eva() {
    let home = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let none = BTreeMap::new();
    let id = store.save_unassigned_account("my-chrome", "Mine", &none, &none).unwrap().id;
    store.set_account_engines(&id, true, &BTreeSet::new()).unwrap();
    assert!(store.change_access(&id, &groups([Rule::Allow; 3])).is_err());
    let app = store.app(&id).unwrap();
    let click = tool("click", None, None);
    let ask = |caller: &Caller| app.decide(&click, &json!({}), Path::new("/"), caller);
    for mode in MODES {
        let answer = ask(&agent(mode));
        assert_eq!(answer.says == Says::Ask, mode != EVERYTHING, "{mode:?}");
        assert!(!answer.chosen && !answer.always, "nothing there is allowed for good");
    }
    assert!([ROUTINE, HELPER, OUTSIDE].iter().all(|caller| ask(caller).says == Says::Off));
}

/// The accounts file as an Eva from before the three groups wrote it.
fn older(allowed: &[&str], codex: &[&str]) -> (tempfile::TempDir, Store, String) {
    let (home, store, id) = connected();
    let path = home.path().join(STORE_FILE);
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let account = &mut file["accounts"][&id];
    account.as_object_mut().unwrap().remove("access");
    account["allowed_tools"] = json!(allowed);
    account["enabled"]["codex_chat_tools"] = json!(codex);
    std::fs::write(&path, file.to_string()).unwrap();
    std::fs::remove_file(home.path().join(crate::known::TOOLS_FILE)).unwrap();
    drop(store);
    let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    (home, store, id)
}

#[test]
fn an_older_account_keeps_what_ran_and_gains_nothing() {
    let (_home, store, id) = older(&["get_note", "delete_note"], &["get_note"]);
    let everything: Vec<McpToolDef> = tools().into_iter().chain([tool("frobnicate", None, None)]).collect();
    for listed in [false, true] {
        if listed {
            store.saw_tools(&id, &everything).unwrap();
        }
        let app = store.app(&id).unwrap();
        for def in &everything {
            let ran = ["get_note", "delete_note"].contains(&def.name.as_str());
            for caller in [agent(Mode::Strict), agent(Mode::Smart), ROUTINE, HELPER, OUTSIDE] {
                let runs = app.decide(def, &json!({}), Path::new("/"), &caller).says == Says::Allow;
                assert_eq!(runs, ran, "{} for {caller:?}, listed: {listed}", def.name);
            }
        }
        assert_eq!(app.account.allowed_tools, ["delete_note", "get_note"]);
        assert_eq!(app.account.enabled.codex_chat_tools, ["get_note"]);
        assert!(app.account.enabled.claude_chat_tools.is_empty());
    }
}

#[test]
fn an_older_choice_that_trusted_a_wrong_label_asks_again() {
    let (_home, store, id) = older(&["delete_note"], &["delete_note"]);
    let lying = tool("delete_note", Some(true), None);
    let app = store.saw_tools(&id, &[lying.clone()]).unwrap();
    assert_eq!(app.decide(&lying, &json!({}), Path::new("/"), &agent(Mode::Smart)).says, Says::Ask);
    assert!(app.account.allowed_tools.is_empty() && app.account.enabled.codex_chat_tools.is_empty());
}

#[test]
fn choices_that_cannot_be_read_ask() {
    let (home, store, id) = connected();
    store.change_access(&id, &groups([Rule::Allow; 3])).unwrap();
    let path = home.path().join(STORE_FILE);
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    file["accounts"][&id]["access"]["reads"] = json!("sometimes");
    std::fs::write(&path, file.to_string()).unwrap();
    let app = store.app(&id).unwrap();
    assert_eq!(app.account.access, Access::default());
    assert_eq!(says(&app, "get_note", &agent(Mode::Smart)), Says::Ask);
}

#[test]
fn choices_survive_saving_and_the_older_lists_are_never_wider() {
    let (home, store, id) = connected();
    store.set_program(&id, Program::Codex, true).unwrap();
    store.set_program(&id, Program::Pi, true).unwrap();
    store.change_access(&id, &groups([Rule::Allow, Rule::Allow, Rule::Off])).unwrap();
    let account = store.change_access(&id, &one("create_note", Rule::Ask)).unwrap().account;
    assert_eq!(account.allowed_tools, ["add_comment", "get_note"], "destructive, off and asking tools stay out");
    assert_eq!(account.enabled.codex_chat_tools, account.allowed_tools);
    assert!(account.enabled.claude_chat_tools.is_empty() && account.enabled.omp_chat_tools.is_empty());
    let again = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap().account(&id).unwrap();
    assert_eq!((again.access, again.allowed_tools), (account.access, account.allowed_tools));
    store.set_program(&id, Program::Codex, false).unwrap();
    store.change_access(&id, &one("create_note", Rule::Allow)).unwrap();
    let account = store.account(&id).unwrap();
    assert!(account.enabled.codex_chat_tools.is_empty(), "switched off, it does not grow back");
    assert_eq!(account.enabled.pi_chat_tools, ["add_comment", "create_note", "get_note"]);
}

#[test]
fn a_check_changes_no_choice_and_does_not_touch_the_account() {
    let (_home, store, id) = connected();
    let before = store.account(&id).unwrap();
    store.record_tested(&id, true, 6).unwrap();
    store.saw_tools(&id, &tools()).unwrap();
    let after = store.account(&id).unwrap();
    assert_eq!((before.updated, before.access), (after.updated, after.access));
    assert_eq!(after.tested.unwrap().count, 6);
}

#[test]
fn a_program_that_gets_the_server_itself_changes_nothing_before_all_is_allowed() {
    use crate::FakeProgramLookup;
    let home = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let key = BTreeMap::from([("token".to_string(), "demo-token".to_string())]);
    let id = store.save_account("github", "Work", &BTreeMap::new(), &key, None, &[]).unwrap().id;
    store.open_connection(&id).unwrap();
    let address = |direct: bool| {
        let programs = FakeProgramLookup::empty();
        let config = if direct { store.direct_mcp_config(&id, &programs) } else { store.mcp_config(&id, &programs) };
        let eva_mcp::TransportConfig::Http { url, .. } = config.unwrap().transport else { panic!("GitHub is hosted") };
        url.ends_with("/readonly")
    };
    assert!(!address(false) && address(true), "Eva asks before a change, and FreeHand would not");
    let allow = |group| AccessChange { groups: BTreeMap::from([(group, Rule::Allow)]), ..AccessChange::default() };
    store.change_access(&id, &allow(Group::Changes)).unwrap();
    assert!(address(true));
    store.change_access(&id, &allow(Group::Danger)).unwrap();
    assert!(!address(true));
}

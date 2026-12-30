use super::*;
use crate::custom_routines::{RoutineInput, SystemLocalClock};

const ACCOUNT: &str = "0123456789abcdef";

struct Eva {
    _dir: tempfile::TempDir,
    cfg: EvaConfig,
    db: EvaDb,
}

fn eva() -> Eva {
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    Eva { _dir: dir, cfg: EvaConfig::default(), db }
}

impl Eva {
    fn agent(&self, name: &str, more: Value) -> String {
        let mut edit = json!({"name": name, "role": "Reviewer", "instructions": "Read the change.\nSay what is wrong.", "read_only": false});
        edit.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        apply(&self.db, serde_json::from_value(edit).unwrap()).unwrap()
    }

    fn routine(&self, agent: &str, name: &str, prompt: &str, schedule: Value) -> routines::CustomRoutineView {
        let schedule: RoutineSchedule = serde_json::from_value(schedule).unwrap();
        let input = RoutineInput::of(name, prompt, agent, &schedule);
        let checked = routines::validate_input(&self.db, &input, None).unwrap();
        assert!(checked.enabled);
        routines::create_routine(&self.db, checked, &SystemLocalClock).unwrap()
    }

    fn skill(&self, name: &str, text: &str) -> String {
        skills::receive(&self.db, &skill(name, text)).unwrap()
    }

    fn pack(&self, id: &str) -> Bundle {
        // As it arrives on the other computer.
        Bundle::read(&self.db, json!(Bundle::pack(&self.db, id).unwrap())).unwrap()
    }

    fn plan(&self, copy: &Bundle) -> Result<Plan, No> {
        Outline::read(json!(copy.outline().unwrap())).unwrap().plan(&self.cfg, &self.db, &SystemLocalClock)
    }

    fn receive(&self, copy: &Bundle) -> Received {
        let plan = self.plan(copy).unwrap();
        copy.receive(&self.cfg, &self.db, &SystemLocalClock, &plan.stamp).unwrap()
    }

    fn options(&self, id: &str) -> Options {
        load(&self.db, id).unwrap().unwrap().options
    }

    fn records(&self) -> Vec<routines::CustomRoutineRecord> {
        routines::list_records(&self.db).unwrap()
    }
}

fn skill(name: &str, text: &str) -> SkillCopy {
    serde_json::from_value(json!({
        "source": "example", "link": "https://example.com/skills", "version": "1",
        "files": {"SKILL.md": format!("---\nname: {name}\ndescription: Checks a change\n---\n{text}\n")},
        "omitted": 0
    }))
    .unwrap()
}

fn chosen(keys: &[&str]) -> Value {
    json!({"accounts": [ACCOUNT], "servers": [], "skills": keys})
}

#[test]
fn copying_a_routine_honors_free_search_on_both_computers() {
    let (from, to) = (eva(), eva());
    let id = from.agent("Reader", json!({}));
    from.routine(&id, "Morning brief", "Read the news.", json!({"kind":"daily","time":"07:00"}));
    let original = from.pack(&id);
    assert!(!serde_json::to_string(&original).unwrap().contains("free_search"));
    assert!(to.receive(&original).unfinished.is_empty());
    assert!(!to.records()[0].free_search);

    from.db.open_conn().unwrap().execute("UPDATE custom_routines SET free_search=1", []).unwrap();
    let restricted = from.pack(&id);
    assert_eq!(to.plan(&restricted).unwrap().routines[0].change, Change::Changed);
    assert!(to.receive(&restricted).unfinished.is_empty());
    assert!(to.records()[0].free_search);
    let fresh = eva();
    assert!(fresh.receive(&restricted).unfinished.is_empty());
    assert!(fresh.records()[0].free_search);

    from.db.open_conn().unwrap().execute("UPDATE custom_routines SET free_search=0, prompt='Read the headlines.'", []).unwrap();
    assert!(to.receive(&from.pack(&id)).unfinished.is_empty());
    let saved = to.records().remove(0);
    assert!(saved.free_search);
    assert_eq!(saved.prompt, "Read the headlines.");
}

#[test]
fn a_new_agent_arrives_without_accounts_and_its_routines_are_off() {
    let (from, to) = (eva(), eva());
    let key = from.skill("check-style", "Look at names.");
    let id = from.agent("Reviewer", json!({"options": {"ask_changes": true, "tools": chosen(&[&key])}}));
    from.routine(&id, "Morning check", "Look at new changes.", json!({"kind": "daily", "time": "09:00"}));

    let copy = from.pack(&id);
    let plan = to.plan(&copy).unwrap();
    assert_eq!((plan.agent, plan.id.as_deref()), (Change::New, None));
    assert_eq!(plan.skills[0].change, Change::New);
    assert_eq!(plan.routines[0].change, Change::New);
    assert_eq!(plan.todo, [Todo::Accounts, Todo::TurnOnRoutines]);
    assert!(to.db.list_dots().unwrap().iter().all(|d| d.name != "Reviewer"), "a review changes nothing");

    let got = to.receive(&copy);
    assert!(got.unfinished.is_empty());
    let new = got.id.unwrap();
    let tools = to.options(&new).tools.expect("a missing selection would allow every account");
    assert!(tools.accounts.is_empty() && tools.servers.is_empty());
    assert_eq!(tools.skills, [key]);
    assert!(to.options(&new).ask_changes);
    let records = to.records();
    assert_eq!(records.len(), 1);
    assert!(!records[0].enabled && records[0].agent == new);
    assert!(to.plan(&copy).unwrap().nothing_to_do());
}

#[test]
fn routines_with_the_same_name_all_arrive() {
    let (from, to) = (eva(), eva());
    let id = from.agent("Reviewer", json!({}));
    for (prompt, time) in [("Look at new changes.", "09:00"), ("Look at open questions.", "17:00")] {
        from.routine(&id, "Check", prompt, json!({"kind": "daily", "time": time}));
    }
    let copy = from.pack(&id);
    assert!(to.plan(&copy).unwrap().routines.iter().all(|r| r.change == Change::New));
    assert!(to.receive(&copy).unfinished.is_empty());
    let prompts = || to.records().into_iter().map(|r| r.prompt).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(prompts(), ["Look at new changes.", "Look at open questions."].map(String::from).into());
    assert!(to.plan(&copy).unwrap().nothing_to_do());

    // One of them changes, and only that one is written again.
    from.db.open_conn().unwrap().execute("UPDATE custom_routines SET prompt='Look at old questions.' WHERE prompt LIKE '%open%'", []).unwrap();
    let copy = from.pack(&id);
    let changes = |change| to.plan(&copy).unwrap().routines.iter().filter(|r| r.change == change).count();
    assert_eq!((changes(Change::Same), changes(Change::Changed)), (1, 1));
    to.receive(&copy);
    assert_eq!(prompts(), ["Look at new changes.", "Look at old questions."].map(String::from).into());
}

#[test]
fn an_agent_without_a_selection_does_not_get_every_account_there() {
    let (from, to) = (eva(), eva());
    let id = from.agent("Reviewer", json!({}));
    assert!(from.options(&id).tools.is_none());
    let copy = from.pack(&id);
    assert!(to.plan(&copy).unwrap().todo.contains(&Todo::Accounts));
    let new = to.receive(&copy).id.unwrap();
    let tools = to.options(&new).tools.unwrap();
    assert!(tools.accounts.is_empty() && tools.servers.is_empty());
    assert_eq!(tools.skills, skills::starter_names());
}

#[test]
fn a_copy_never_may_do_more_than_the_original() {
    let (from, to) = (eva(), eva());
    let id = from.agent("Reader", json!({"read_only": true}));
    let new = to.receive(&from.pack(&id)).id.unwrap();
    assert_eq!(to.db.get_dot(&new).unwrap().unwrap().capability, "read_only");

    // A project editor cannot arrive as one on a computer set to Safe.
    let safe = eva();
    let id = from.agent("Editor", json!({}));
    eva_worklevel::set(&safe.db.data_dir(), WorkLevel::Safe, eva_worklevel::SetFrom::Computer).unwrap();
    let copy = from.pack(&id);
    assert!(safe.plan(&copy).unwrap().todo.contains(&Todo::ReadOnly));
    let new = safe.receive(&copy).id.unwrap();
    assert_eq!(safe.db.get_dot(&new).unwrap().unwrap().capability, "read_only");
}

#[test]
fn a_copy_stays_off_the_internet_when_the_original_does() {
    let (from, to) = (eva(), eva());
    let id = from.agent("Reader", json!({"options": {"internet": false}}));
    let copy = from.pack(&id);
    assert_eq!(json!(copy)["internet"], false);
    assert!(!to.options(&to.receive(&copy).id.unwrap()).internet);
    // The setting is named only when it is off, so an older Eva can still take every other copy.
    let id = from.agent("Editor", json!({}));
    let copy = from.pack(&id);
    assert!(json!(copy).get("internet").is_none() && json!(from.options(&id)).get("internet").is_none());
    assert!(to.options(&to.receive(&copy).id.unwrap()).internet);
}

#[test]
fn an_agent_that_is_there_keeps_what_was_chosen_there() {
    let (from, to) = (eva(), eva());
    let old_key = to.skill("check-style", "Old text.");
    let there = to.agent("Reviewer", json!({"instructions": "Old words.", "read_only": true, "options": {"tools": chosen(&[&old_key])}}));
    to.agent("Second", json!({"options": {"tools": chosen(&[&old_key])}}));
    let routine = to.routine(&there, "Morning check", "Old request.", json!({"kind": "daily", "time": "08:00"}));
    to.db.open_conn().unwrap().execute(
        "UPDATE custom_routines SET plugins_json='[\"0123456789abcdef\"]', sites_json='[\"example.com\"]', browser='my_chrome', send_result=1", []).unwrap();

    let key = from.skill("check-style", "New text.");
    let id = from.agent("Reviewer", json!({"options": {"tools": chosen(&[&key])}}));
    from.routine(&id, "Morning check", "New request.", json!({"kind": "daily", "time": "09:00"}));
    let copy = from.pack(&id);
    let plan = to.plan(&copy).unwrap();
    assert_eq!((plan.agent, plan.id.as_deref()), (Change::Changed, Some(there.as_str())));
    assert_eq!(plan.parts, [Part::Instructions]);
    assert_eq!(plan.now.as_ref().unwrap().instructions, "Old words.");
    assert_eq!(plan.skills[0].change, Change::Changed);
    assert_eq!(plan.skills[0].used_by.len(), 2, "the owner sees who else uses the skill");
    let planned = &plan.routines[0];
    assert!(planned.change == Change::Changed && planned.switches_off);
    assert_eq!(planned.now.as_ref().unwrap().prompt, "Old request.");

    assert!(to.receive(&copy).unfinished.is_empty());
    let dot = to.db.get_dot(&there).unwrap().unwrap();
    assert_eq!((dot.capability.as_str(), dot.instructions.as_str()), ("read_only", "Read the change.\nSay what is wrong."));
    let tools = to.options(&there).tools.unwrap();
    assert_eq!((tools.accounts, tools.skills), (vec![ACCOUNT.to_string()], vec![key]));
    let now = to.records().remove(0);
    assert_eq!((now.id, now.prompt.as_str(), now.enabled), (routine.id, "New request.", false));
    assert_eq!((now.plugins, now.sites), (vec![ACCOUNT.to_string()], vec!["example.com".to_string()]));
    assert_eq!(now.browser, routines::Browser::MyChrome);
    assert!(!now.send_result, "nobody here read what this routine does now");
    // The choice belongs to one computer. A copy of this routine never brings it along.
    let copy = to.pack(&there);
    let packed = serde_json::to_string(&copy).unwrap();
    assert!(!packed.contains("chrome") && !packed.contains("send_result"));
    let third = eva();
    assert!(third.receive(&copy).unfinished.is_empty());
    let copied = third.records().remove(0);
    assert!(copied.browser == routines::Browser::Own && copied.sites.is_empty() && !copied.enabled);
}

#[test]
fn a_copy_that_was_reviewed_before_a_change_is_refused() {
    let (from, to) = (eva(), eva());
    let id = from.agent("Reviewer", json!({}));
    let there = to.agent("Reviewer", json!({"instructions": "Old words."}));
    let copy = from.pack(&id);
    let stamp = to.plan(&copy).unwrap().stamp;
    let run = |copy: &Bundle, stamp: &str| copy.receive(&to.cfg, &to.db, &SystemLocalClock, stamp).map(|_| ());

    to.agent("Reviewer", json!({"id": there, "revision": 1, "instructions": "Edited there."}));
    assert_eq!(run(&copy, &stamp), Err(No::Changed));
    let stamp = to.plan(&copy).unwrap().stamp;
    from.agent("Reviewer", json!({"id": id, "revision": 1, "instructions": "Edited here."}));
    assert_eq!(run(&from.pack(&id), &stamp), Err(No::Changed));
    assert_eq!(to.db.get_dot(&there).unwrap().unwrap().instructions, "Edited there.");
}

#[test]
fn an_outline_holds_names_and_no_text() {
    let from = eva();
    let key = from.skill("check-style", "Skill words.");
    let id = from.agent("Reviewer", json!({"options": {"tools": chosen(&[&key])}}));
    from.routine(&id, "Morning check", "Request words.", json!({"kind": "manual"}));
    let copy = from.pack(&id);
    let outline = json!(copy.outline().unwrap()).to_string();
    for text in ["Read the change", "Skill words", "Request words"] {
        assert!(json!(copy).to_string().contains(text));
        assert!(!outline.contains(text), "{text}");
    }
    assert!(outline.contains("Morning check") && outline.contains("check-style"));
}

#[test]
fn private_settings_are_never_in_a_copy() {
    let from = eva();
    let id = from.agent("Reviewer", json!({
        "options": {"model": {"engine": "claude", "profile": "", "model": "", "effort": ""}, "tools": chosen(&[])},
        "memory": {"preferences": "The owner likes short answers.", "facts": ""}
    }));
    let sent = json!(from.pack(&id));
    let text = sent.to_string();
    for private in [ACCOUNT, "short answers", "claude", &from.db.data_dir().display().to_string()] {
        assert!(!text.contains(private), "{private}");
    }
    assert_eq!(sent["stays_behind"], json!({"model": true, "accounts": true, "project": false, "screen": false, "other_skills": false}));
}

#[test]
fn a_password_in_any_text_stops_the_copy_on_both_sides() {
    let (from, to) = (eva(), eva());
    let id = from.agent("Reviewer", json!({}));
    let clean = json!(from.pack(&id));
    let key = format!("sk-ant-api03-{}", "a1B2".repeat(12));
    from.routine(&id, "Morning check", &format!("Use {key} to sign in."), json!({"kind": "manual"}));
    assert_eq!(Bundle::pack(&from.db, &id).map(|_| ()), Err(No::Secret));

    let mut sent = clean;
    sent["agent"]["instructions"] = json!(format!("Use {key}."));
    assert_eq!(Bundle::read(&to.db, sent).map(|_| ()), Err(No::Secret));
}

#[test]
fn unexpected_answers_are_refused_whole() {
    let from = eva();
    let id = from.agent("Reviewer", json!({}));
    let good = json!(from.pack(&id));
    let refused = |path: &str, value: Value| {
        let mut bad = good.clone();
        match path.rsplit_once('/') {
            Some((parent, last)) => bad.pointer_mut(parent).unwrap()[last] = value,
            None => bad[path] = value,
        }
        assert_eq!(Bundle::read(&from.db, bad).map(|_| ()), Err(No::Unreadable), "{path}");
    };
    refused("format", json!("eva-agent-copy-2"));
    refused("accounts", json!([ACCOUNT]));
    refused("id", json!("--all"));
    refused("/agent/name", json!("Eva\u{1b}[2J"));
    refused("/agent/capability", json!("orchestrator"));
    refused("/agent/instructions", json!("\u{202e}hidden"));

    let plan = json!(from.plan(&from.pack(&id)).unwrap());
    assert!(Plan::read(plan.clone()).is_ok());
    for (field, value) in [("id", json!("../x")), ("stamp", json!("short")), ("note", json!("run this"))] {
        let mut bad = plan.clone();
        bad[field] = value;
        assert_eq!(Plan::read(bad), Err(No::Unreadable), "{field}");
    }
}

#[test]
fn the_wrong_agent_is_never_changed() {
    let (from, to) = (eva(), eva());
    let id = from.agent("Reviewer", json!({}));
    let there = to.agent("Reviewer", json!({}));
    to.agent("Editor", json!({"id": there, "revision": 1}));
    to.agent("Reviewer Two", json!({}));
    // Same id, another name: the same agent, renamed there.
    assert_eq!(to.plan(&from.pack(&id)).unwrap().id, Some(there.clone()));
    let two = to.db.list_dots().unwrap().into_iter().find(|d| d.name == "Reviewer Two").unwrap().id;
    to.agent("Reviewer", json!({"id": two, "revision": 1}));
    assert_eq!(to.plan(&from.pack(&id)).map(|_| ()), Err(No::NameTaken));

    to.agent("Editor", json!({"id": there, "revision": 2, "archived": true}));
    let id = from.agent("Editor", json!({}));
    assert_eq!(to.plan(&from.pack(&id)).map(|_| ()), Err(No::Archived));
}

#[test]
fn routines_that_cannot_work_there_stay_out_with_a_reason() {
    let (from, mut to) = (eva(), eva());
    let id = from.agent("Reviewer", json!({}));
    from.routine(&id, "Old date", "Say hello.", json!({"kind": "once", "time": "09:00", "on": "2020-01-02"}));
    from.routine(&id, "Any time", "Say hello.", json!({"kind": "manual"}));
    let copy = from.pack(&id);
    let whys = |to: &Eva| {
        let plan = to.plan(&copy).unwrap();
        let mut whys: Vec<_> = plan.routines.iter().map(|r| (r.name.clone(), r.why)).collect();
        whys.sort_by(|a, b| a.0.cmp(&b.0));
        whys.into_iter().map(|(_, why)| why).collect::<Vec<_>>()
    };
    assert_eq!(whys(&to), [None, Some(Why::DatePassed)]);
    to.cfg.routines.max_custom = 0;
    assert_eq!(whys(&to), [Some(Why::NoRoom), Some(Why::DatePassed)]);
    to.cfg.routines.custom_enabled = false;
    assert_eq!(whys(&to), [Some(Why::RoutinesOff); 2]);
    to.receive(&copy);
    assert!(to.records().is_empty());
}

#[test]
fn a_skill_that_eva_includes_is_left_alone() {
    let to = eva();
    let starter = skills::starter_names().remove(0);
    let mark = skill(&starter, "Other text.").mark().unwrap();
    assert!(matches!(skills::standing(&to.db, &mark), Ok(Standing::Starter)));
    assert!(skills::receive(&to.db, &skill(&starter, "Other text.")).is_err());
}

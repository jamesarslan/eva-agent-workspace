//! One press gives a chat the browser. What it may do, and what it leaves alone.
use super::*;

fn agent(db: &EvaDb, id: &str) {
    db.upsert_dot(&crate::db::DotProfile {
        id: id.into(), name: id.into(), role: "Assistant".into(), capability: "orchestrator".into(),
        model_tier: "tier0_local_gpu".into(), instructions: "Be brief.".into(), schedule_cron: String::new(), enabled: true,
        updated_at: String::new(),
    }).unwrap();
}
/// Eva as she is before anybody saved something for an agent, with two of her chats.
fn desk() -> (tempfile::TempDir, EvaDb, [String; 2]) {
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    agent(&db, "eva");
    let chat = |title| db.create_thread("eva", title).unwrap().id;
    let chats = [chat("One"), chat("Two")];
    (dir, db, chats)
}
/// A screen helper whose browser is there at once.
#[cfg(unix)]
fn helper() -> Result<Command> {
    let hello = json!({"ok":true,"desktop":false,"width":super::super::super::WIDTH,"height":super::super::super::HEIGHT,
        "live":true,"language":super::super::super::LANGUAGE});
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", "while read -r line; do echo \"$0\"; done", &hello.to_string()])
        .stdin(Stdio::piped()).stdout(Stdio::piped());
    Ok(cmd)
}
fn nothing() -> Result<Value> {
    Ok(Value::Null)
}
fn never(_: &Preferences) -> impl Fn() -> Result<Command> + Send + 'static {
    || panic!("no browser may start here")
}

#[cfg(unix)]
#[test]
fn one_press_turns_the_browser_on_starts_it_and_gives_it_to_this_chat() {
    let (_dir, db, [one, two]) = desk();
    let hub = Hub::default();
    let open = |thread: &str| hub.open_with(&db, "eva", thread, nothing, |_| helper);
    let now = open(&one).unwrap();
    assert_eq!((&now["thread"], &now["ready"], &now["revision"]), (&json!(one), &json!(true), &json!(1)));
    assert!(hub.for_thread("eva", &one, 1).is_some_and(|control| control.valid()));
    // Nothing else about the agent changed: it looks the same, still uses the shared notes and keeps
    // no sign-ins.
    let saved = agent_spaces::load(&db, "eva").unwrap().unwrap();
    let mut before = json!(agent_spaces::Options::default());
    before["screen"] = json!("browser");
    before["shared_memory"] = json!(true);
    before["color"] = json!("#fc9959");
    assert_eq!(json!(saved.options), before);
    assert_eq!(db.get_dot("eva").unwrap().unwrap().instructions, "Be brief.");

    // Pressing again changes nothing, and another chat gets it as soon as this one rests.
    assert_eq!(open(&one).unwrap()["session"], now["session"]);
    let control = hub.for_thread("eva", &one, 1).unwrap();
    let turn = crate::activity::TurnRecorder::start(&db, "eva", &one, Box::new(|_| {}));
    assert_eq!(open(&two), Err("in_use"));
    drop(turn);
    assert_eq!(open(&two).unwrap()["thread"], json!(two));
    assert_eq!(control.ended(), Some(ended::OTHER_CHAT));
    assert!(hub.for_thread("eva", &one, 1).is_none());
}

#[test]
fn a_press_that_cannot_work_changes_nothing() {
    let (_dir, db, [one, _]) = desk();
    let hub = Hub::default();
    let open = |agent: &str, thread: &str| hub.open_with(&db, agent, thread, nothing, never);
    assert_eq!(open("eva", "th-unknown"), Err("thread"));
    assert_eq!(open("nobody", &one), Err("changed"));
    db.open_conn().unwrap().execute_batch(&format!(
        "INSERT INTO projects(id,name,folder,shown,sandbox_enabled,created_at) VALUES('box','Box','/srv/box',1,1,'now');
         UPDATE threads SET project_id='box' WHERE id='{one}';")).unwrap();
    assert_eq!(open("eva", &one), Err("sandbox"));
    assert!(agent_spaces::load(&db, "eva").unwrap().is_none());

    // What has to be fetched first is asked before anything is turned on or started.
    let (_dir, db, [one, _]) = desk();
    let first = || Ok(json!({"text":"A small browser","megabytes":101}));
    let asked = hub.open_with(&db, "eva", &one, first, never).unwrap();
    assert_eq!(asked, json!({"active":false,"first":{"text":"A small browser","megabytes":101}}));
    assert_eq!(hub.open_with(&db, "eva", &one, || Err("chrome"), never), Err("chrome"));
    assert!(agent_spaces::load(&db, "eva").unwrap().is_none());
}

#[test]
fn a_press_leaves_a_screen_alone_that_a_routine_reads_with() {
    let (_dir, db, hub, control, _rx) = super::returns::desk();
    agent(&db, "profile");
    let thread = db.create_thread("profile", "One").unwrap().id;
    control.guard.routine.store(true, SeqCst);
    assert_eq!(hub.open_with(&db, "profile", &thread, nothing, never), Err("in_use"));
    assert!(control.valid());
}

#[test]
fn a_mac_asks_for_its_small_browser_until_it_has_one() {
    let needed = |installed: bool| {
        super::super::super::needed(json!({"installed":installed,"megabytes":101}), || installed)
    };
    let asked = needed(false).unwrap();
    assert_eq!((&asked["megabytes"], asked["text"].as_str().is_some_and(|t| t.contains("small browser"))), (&json!(101), true));
    assert_eq!(needed(true), Ok(Value::Null));
    // Any other system uses its ordinary browser.
    assert_eq!(super::super::super::needed(Value::Null, || true), Ok(Value::Null));
    assert_eq!(super::super::super::needed(Value::Null, || false), Err("chrome"));
}

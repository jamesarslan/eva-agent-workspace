//! Every way a screen goes away during an answer, and the two in which it comes back.
use super::*;

/// An agent with a browser, whose chat "one" has the screen.
pub(super) fn desk() -> (tempfile::TempDir, EvaDb, Hub, Control, Receiver<Ticket>) {
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    db.open_conn().unwrap().execute(
        "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('profile',4,'key',1,0,?1)",
        [json!({"screen":"browser"}).to_string()],
    ).unwrap();
    let (hub, control, rx) = setup();
    (dir, db, hub, control, rx)
}
fn ask(hub: &Hub, db: &EvaDb, op: &str, session: &str, back: bool) -> Result<Value> {
    hub.request(db, "profile", Request { op: op.into(), session: session.into(), back, ..Default::default() })
}
fn observe() -> Action {
    Action::browser("observe", "")
}

#[test]
fn a_page_that_is_loaded_again_takes_nothing_over_and_the_chat_keeps_its_screen() {
    let (_dir, db, hub, control, rx) = desk();
    let hits = Arc::new(AtomicUsize::new(0));
    let (count, guard) = (Count(hits.clone()), control.guard.clone());
    std::thread::spawn(move || run(count, rx, guard, || Err("unavailable")));
    let left = ask(&hub, &db, "leave", "old", true).unwrap();
    assert_eq!((&left["thread"], &left["session"]), (&json!("one"), &json!("old")));
    // Nobody can see and stop it, so nothing happens. Not even for a step that waited already.
    assert!(!control.valid() && control.away() && control.ended().is_none());
    assert_eq!(post(&control).recv().unwrap(), Err("away"));
    control.guard.gave_up.store(true, SeqCst);
    assert_eq!(control.act(&observe()), Err("away"));
    assert_eq!(hits.load(SeqCst), 0);
    // The page is back and looks.
    ask(&hub, &db, "look", "old", false).unwrap();
    assert!(control.valid());
    control.act(&observe()).unwrap();
    assert_eq!(hits.load(SeqCst), 2);
}

#[test]
fn a_step_waits_for_a_window_that_comes_back_and_stops_waiting_with_the_answer() {
    let (_dir, _db, _hub, control, rx) = desk();
    let guard = control.guard.clone();
    std::thread::spawn(move || run(Count(Default::default()), rx, guard, || Err("unavailable")));
    control.seen(false);
    std::thread::scope(|threads| {
        let step = threads.spawn(|| control.act(&observe()));
        std::thread::sleep(Duration::from_millis(250));
        assert!(!step.is_finished());
        control.seen(true);
        assert!(step.join().unwrap().is_ok());
        control.seen(false);
        let step = threads.spawn(|| control.act(&observe()));
        control.cancel.store(true, SeqCst);
        assert_eq!(step.join().unwrap(), Err("away"));
    });
}

#[test]
fn a_look_after_the_time_is_over_does_not_bring_the_screen_back() {
    for op in ["look", "frame", "status", "leave", "watch", "chat"] {
        let (_dir, db, hub, control, _rx) = desk();
        *control.guard.last_view.lock().unwrap() = Instant::now() - KEPT;
        match op {
            "watch" => assert!(hub.begin_view("profile", "old").is_err()),
            "chat" => assert!(hub.for_thread("profile", "one", 4).is_none()),
            "status" => assert_eq!(ask(&hub, &db, op, "", false).unwrap()["thread"], ""),
            _ => assert_eq!(ask(&hub, &db, op, "old", true), Err("changed"), "{op}"),
        }
        control.seen(true);
        assert_eq!((control.valid(), control.ended()), (false, Some(ended::UNSEEN)), "{op}");
    }
}

#[test]
fn a_closed_panel_keeps_the_screen_only_for_an_answer_that_still_runs() {
    let (_dir, db, hub, control, _rx) = desk();
    let turn = crate::activity::TurnRecorder::start(&db, "profile", "one", Box::new(|_| {}));
    ask(&hub, &db, "leave", "old", false).unwrap();
    assert!(control.away());
    drop(turn);
    assert_eq!(ask(&hub, &db, "leave", "old", false).unwrap()["thread"], "");
    assert_eq!(control.ended(), Some(ended::LEFT));
}

#[test]
fn the_screen_beside_a_chat_is_open_only_while_the_person_looks_at_it() {
    let (_dir, db, hub, control, _rx) = desk();
    let beside = |thread| hub.beside("profile", thread, 4).map(|control| control.is_some());
    assert_eq!((beside("one"), beside("two")), (Some(true), None), "another chat has it");
    ask(&hub, &db, "take", "old", false).unwrap();
    assert_eq!(beside("one"), Some(false));
    control.seen(false);
    assert_eq!(beside("one"), None);
}

#[test]
fn every_end_of_a_screen_has_its_own_true_reason() {
    type End = fn(&Hub, &EvaDb, &Control);
    let ends: [(End, &str); 7] = [
        (|hub, db, _| drop(ask(hub, db, "take", "old", false)), ended::TAKEN),
        (|hub, db, _| drop(ask(hub, db, "leave", "old", false)), ended::LEFT),
        (|hub, db, _| drop(ask(hub, db, "stop", "old", false)), ended::STOPPED),
        (|hub, _, _| hub.invalidate("profile"), ended::SETTINGS),
        (|hub, _, control| {
            control.seen(false);
            hub.close_idle("profile").unwrap();
        }, ended::SIGN_IN),
        (|hub, _, control| {
            *control.guard.last_view.lock().unwrap() = Instant::now() - KEPT;
            drop(hub.lend_with("profile", &profile(4), "daily", || Err("unavailable")).unwrap());
        }, ended::ROUTINE),
        (|_, _, control| {
            // The browser ends and does not start again.
            let (tx, rx) = mpsc::sync_channel(1);
            let (reply, _answer) = mpsc::sync_channel(1);
            tx.send(Ticket { serial: 1, request: json!({"op":"tabs"}), reply }).unwrap();
            run(Dies(1), rx, control.guard.clone(), || Err("chrome"));
        }, ended::DIED),
    ];
    for (end, why) in ends {
        let (_dir, db, hub, control, rx) = desk();
        let guard = control.guard.clone();
        std::thread::spawn(move || run(Count(Default::default()), rx, guard, || Err("unavailable")));
        assert_eq!(control.ended(), None);
        end(&hub, &db, &control);
        assert_eq!(control.ended(), Some(why));
        assert_eq!(control.act(&observe()), Err("changed"), "{why}");
    }
}

/// A browser that ends at its nth step.
struct Dies(usize);
impl Transport for Dies {
    fn exchange(&mut self, data: &Value) -> Result<Value> {
        self.0 -= 1;
        if self.0 == 0 { Err("closed") } else { Ok(data.clone()) }
    }
}

#[test]
fn a_browser_that_dies_starts_again_once_and_repeats_no_step() {
    let (_dir, db, hub, control, rx) = desk();
    let guard = control.guard.clone();
    let starts = Arc::new(AtomicUsize::new(0));
    let again = starts.clone();
    std::thread::spawn(move || run(Dies(2), rx, guard, move || {
        again.fetch_add(1, SeqCst);
        Ok(Dies(4))
    }));
    control.act(&observe()).unwrap();
    let click = Action { op: "click".into(), surface: "browser".into(), x: Some(4), y: Some(4), ..Default::default() };
    assert_eq!(control.act(&click), Err("restarted"));
    assert!(control.valid(), "the chat keeps its screen");
    control.act(&Action::browser("open", "https://example.com")).unwrap();
    for _ in 0..2 {
        control.act(&observe()).unwrap();
    }
    // The second end within minutes is final, for the chat and for the person.
    assert!(ask(&hub, &db, "look", "old", false).is_err());
    assert_eq!((control.ended(), starts.load(SeqCst)), (Some(ended::DIED), 1));
    assert_eq!(ask(&hub, &db, "status", "", false).unwrap()["active"], false);
}

#[test]
fn a_restart_that_the_person_saw_first_is_told_to_the_agent_as_well() {
    let (_dir, db, hub, control, rx) = desk();
    let guard = control.guard.clone();
    std::thread::spawn(move || run(Dies(1), rx, guard, || Ok(Dies(9))));
    assert_eq!(ask(&hub, &db, "look", "old", false), Err("restarted"));
    assert_eq!(control.act(&observe()), Err("restarted"));
    control.act(&observe()).unwrap();
}

#[tokio::test]
async fn whoever_looks_reads_why_the_browser_is_a_new_one_or_gone() {
    let (_dir, _db, hub, control, rx) = desk();
    let guard = control.guard.clone();
    std::thread::spawn(move || run(Dies(1), rx, guard, || Ok(Dies(2))));
    let (view, _) = hub.begin_view("profile", "old").unwrap();
    let stream = super::super::super::live::stream(hub.clone(), "profile".into(), "old".into(), view, true, false);
    let seen = tokio::spawn(axum::body::to_bytes(stream.into_body(), 1 << 20));
    // Looking starts the pictures, which is the first step here. The next ones end the browser for good.
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        if control.issue(json!({"op":"tabs"})) == Err("closed") {
            break;
        }
    }
    let lines = String::from_utf8(seen.await.unwrap().unwrap().to_vec()).unwrap();
    let last: Value = serde_json::from_str(lines.lines().last().unwrap()).unwrap();
    assert_eq!(last, json!({"ended":true,"why":ended::DIED}));
    assert_eq!(lines.matches("Eva started it again").count(), 1, "{lines}");
}

/// A browser with one page more than Eva keeps, one that is no website and one with a very long
/// address. It is asked only for its addresses.
struct Quiet;
impl Transport for Quiet {
    fn exchange(&mut self, data: &Value) -> Result<Value> {
        assert_eq!(data, &json!({"op":"addresses"}));
        let mut open = vec!["https://example.com/plan?key=1".to_owned(), "ftp://example.com/".into(), format!("https://example.com/{}", "a".repeat(9000))];
        open.extend((0..20).map(|n| format!("https://example.com/{n}/{}", "b".repeat(4000))));
        screen_fields(data, json!({"ok":true,"addresses":open}))
    }
}

#[cfg(unix)]
#[test]
fn a_browser_nobody_used_ends_and_comes_back_once_with_its_pages() {
    let (dir, db, hub, held, _rx) = desk();
    let p = agent_spaces::load(&db, "profile").unwrap().unwrap();
    // The full addresses are nothing an agent can ask for or be told on the way.
    assert_eq!(held.act(&Action::browser("addresses", "")), Err("request"));
    let slip = json!({"ok":true,"text":"page","addresses":["https://example.com/plan?key=1"]});
    assert_eq!(screen_fields(&json!({"op":"observe"}), slip).unwrap(), json!({"ok":true,"text":"page"}));

    let guard = Arc::new(Guard { idle: Duration::from_millis(20), ..Guard::new() });
    let (tx, rx) = mpsc::sync_channel(1);
    let control = Control::of(tx, guard.clone());
    run(Quiet, rx, guard.clone(), || Err("unavailable"));
    assert_eq!(control.ended(), Some(ended::IDLE));

    hub.0.lock().unwrap().clear();
    hub.2.lock().unwrap().insert("profile".into(), (p.profile_id.clone(), guard));
    assert!(hub.pages("profile", &Preferences { profile_id: "other".into(), ..p.clone() }).is_empty());
    let pages = hub.pages("profile", &p);
    // They are few enough for the one line that starts a browser, or it would never start again.
    assert_eq!((pages.len(), pages[0].as_str()), (super::super::super::browser::MAX_BACK, "https://example.com/plan?key=1"));
    assert!(json!(pages).to_string().len() < 60 * 1024);

    // Stands in for the helper and writes down what it is told. A look ends it, like a crash.
    let begun = dir.path().join("begun");
    let helper = || {
        let begun = begun.clone();
        let hello = json!({"ok":true,"desktop":false,"width":super::super::super::WIDTH,
            "height":super::super::super::HEIGHT,"live":true,"language":super::super::super::LANGUAGE});
        move || {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", "while read -r line; do echo \"$line\" >> \"$1\"; case \"$line\" in *observe*) exit;; esac; echo \"$0\"; done", &hello.to_string()])
                .arg(&begun).stdin(Stdio::piped()).stdout(Stdio::piped());
            Ok(cmd)
        }
    };
    let told = || -> Vec<Value> {
        let lines = std::fs::read_to_string(&begun).unwrap();
        lines.lines().map(|line| serde_json::from_str(line).unwrap()).filter(|line: &Value| line["id"].is_string()).collect()
    };
    // A routine begins with an empty page, and the pages go on waiting for the person.
    drop(hub.lend_with("profile", &p, "daily", helper()).unwrap());
    assert_eq!((told().len(), &told()[0]["pages"]), (1, &Value::Null));
    assert_eq!(hub.pages("profile", &p), pages);

    // Every chat of this agent shares the one browser, however often it is asked for.
    let start = || hub.start("profile", &p, false, helper());
    let key = start().unwrap()["session"].clone();
    assert_eq!(start().unwrap()["session"], key);
    assert_eq!((told().len(), &told()[1]["pages"]), (2, &json!(pages)));
    // After a crash the pages are gone, as the chat reads.
    let control = hub.0.lock().unwrap()["profile"].control.clone();
    assert_eq!(control.issue(json!({"op":"observe"})), Err("restarted"));
    assert_eq!((told().len(), &told()[2]["pages"]), (3, &Value::Null));
    // It is running with them now, and a change of the settings forgets them.
    assert!(hub.pages("profile", &p).is_empty());
    hub.invalidate("profile");
    assert!(hub.2.lock().unwrap().is_empty());
}

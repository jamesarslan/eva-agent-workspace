use super::*;
use crate::custom_routines::{create_routine, get_record, RoutineSchedule, ScheduleKind, ValidatedRoutine};

fn open() -> (tempfile::TempDir, EvaDb) {
    let home = tempfile::tempdir().unwrap();
    let db = EvaDb::open(home.path().join("eva.db")).unwrap();
    (home, db)
}

fn routine(db: &EvaDb, name: &str, sites: &[&str]) -> String {
    let v = ValidatedRoutine {
        name: name.into(),
        prompt: "Read what is new.".into(),
        agent: "eva".into(),
        model: None,
        schedule: RoutineSchedule { kind: ScheduleKind::Daily, time: Some("07:00".into()), hours: None, when: None, on: None },
        enabled: true,
        plugins: Vec::new(),
        sites: sites.iter().map(|s| s.to_string()).collect(),
        browser: Default::default(),
        send_result: None,
        free_search: None,
        apps_only: None,
    };
    create_routine(db, v, &SystemLocalClock).unwrap().id
}

/// The card of a setup that an older Eva finished, in a chat of its own.
fn card(db: &EvaDb, routine: &str, sign_in: &[&str]) -> String {
    let thread = db.create_thread("eva", "Make a brief").unwrap().id;
    let message = db.append_message_in_thread("eva", &thread, "assistant", "demo", "Ready").unwrap().id;
    let done = json!({"agent":{"id":"eva","name":"Eva"},"routine":{"id":routine},"sign_in":sign_in,"connect":[]});
    db.open_conn().unwrap().execute(
        "INSERT INTO agent_suggestions(id,dot_id,message_id,project,created,data,done) VALUES(?1,'eva',?2,'',unixepoch(),'{}',?3)",
        params![uuid::Uuid::new_v4().simple().to_string(), message, done.to_string()],
    ).unwrap();
    thread
}

fn run(db: &EvaDb, routine: &str, outcome: &str, refused: &[&str]) {
    db.open_conn().unwrap().execute(
        "INSERT INTO custom_routine_runs(id,routine_id,started_at,outcome,refused_json,seq) VALUES(?1,?2,?3,?4,?5,1)",
        params![uuid::Uuid::new_v4().to_string(), routine, now(), outcome, json!(refused).to_string()],
    ).unwrap();
}

fn states(db: &EvaDb) -> Vec<(String, Status)> {
    of_agent(db, "eva").into_iter().map(|s| (s.what, s.state)).collect()
}

#[test]
fn setups_of_an_older_eva_get_their_steps_once() {
    let (_home, db) = open();
    let brief = routine(&db, "Brief", &[]);
    card(&db, &brief, &["https://slack.com", "mail.example.com"]);
    let news = routine(&db, "News", &["news.example.com"]);
    card(&db, &news, &[]);
    run(&db, &news, "done", &[]);
    let calendar = routine(&db, "Calendar", &["calendar.example.com"]);
    card(&db, &calendar, &["calendar.example.com"]);
    run(&db, &calendar, "failed", &["Could not read calendar.example.com: it moved to www.example.com, which this routine may not read."]);

    upgrade(&db).unwrap();
    let sites = |id: &str| get_record(&db, id).unwrap().unwrap().sites;
    assert_eq!(sites(&brief), ["slack.com", "mail.example.com", "app.slack.com"]);
    assert_eq!(states(&db), [
        ("slack.com".to_owned(), Status::Open),
        ("mail.example.com".into(), Status::Open),
        // Its last run worked, so nobody has to sign in again.
        ("news.example.com".into(), Status::Done),
        ("calendar.example.com".into(), Status::Open),
    ]);
    let seen = overview(&db).unwrap();
    assert_eq!(seen["routines"][&brief]["waits"], "Waits for the sign-in to slack.com and mail.example.com");
    assert_eq!(seen["routines"][&calendar]["steps"][1]["kind"], "first_run");
    assert_eq!(seen["routines"][&calendar]["steps"][1]["state"], "failed");
    assert_eq!(seen["routines"][&news]["missing"], "");

    // A site that is taken out later stays out.
    custom_routines::set_sites(&db, &brief, &[]).unwrap();
    upgrade(&db).unwrap();
    assert!(sites(&brief).is_empty());
}

#[test]
fn the_sign_in_window_settles_the_sites_it_was_about() {
    let (_home, db) = open();
    let sites = ["slack.com".to_owned(), "mail.example.com".into()];
    need(&db, "eva", "", "sign_in", &sites).unwrap();
    window(&db, "eva", &json!({"signing_in":true,"sites":[{"host":"slack.com","state":"open"}]}));
    assert_eq!(of_agent(&db, "eva")[0].note, OPENED);
    // The check found that one site still asks, under its other address.
    let answer = json!({"active":false,"sites":[{"host":"app.slack.com","state":"asks"},{"host":"mail.example.com","state":"signed_in"}]});
    window(&db, "eva", &answer);
    assert_eq!(states(&db), [("slack.com".to_owned(), Status::Open), ("mail.example.com".into(), Status::Done)]);
    assert_eq!(of_agent(&db, "eva")[0].note, STILL_ASKS);
    // Opening the window again keeps what works. Without a clear answer, the person's word counts.
    window(&db, "eva", &json!({"sites":[{"host":"slack.com","state":"open"},{"host":"mail.example.com","state":"open"}]}));
    assert_eq!(states(&db)[1].1, Status::Done);
    window(&db, "eva", &json!({"sites":[{"host":"slack.com","state":"unknown","note":"The site did not answer in time."}]}));
    assert_eq!(states(&db)[0].1, Status::Done);
    assert_eq!(of_agent(&db, "eva")[0].note, format!("{UNSURE} The site did not answer in time."));
    // A site from the Screen tab is no unfinished setup. Once it works, no routine asks for it.
    let other = |state: &str| json!({"sites":[{"host":"news.example.com","state":state}]});
    window(&db, "eva", &other("open"));
    window(&db, "eva", &other("asks"));
    assert_eq!(states(&db).len(), 2);
    window(&db, "eva", &other("signed_in"));
    assert_eq!(states(&db)[2], ("news.example.com".to_owned(), Status::Done));
    // The same step is never asked for twice.
    assert!(need(&db, "eva", "", "sign_in", &sites).unwrap().is_empty());
}

#[test]
fn a_step_goes_with_the_last_routine_that_needed_it() {
    let (_home, db) = open();
    need(&db, "eva", "", "sign_in", &["mail.example.com".into(), "chat.example.com".into()]).unwrap();
    let one = routine(&db, "One", &["mail.example.com", "chat.example.com"]);
    let two = routine(&db, "Two", &["mail.example.com"]);
    custom_routines::delete_routine(&db, &one).unwrap();
    assert_eq!(states(&db), [("mail.example.com".to_owned(), Status::Open)]);
    window(&db, "eva", &json!({"sites":[{"host":"mail.example.com","state":"signed_in"}]}));
    custom_routines::delete_routine(&db, &two).unwrap();
    assert_eq!(states(&db), [("mail.example.com".to_owned(), Status::Done)], "a sign-in that works is kept");
}

#[test]
fn change_in_chat_opens_the_chat_that_made_it_or_a_new_one() {
    let (_home, db) = open();
    let brief = routine(&db, "Brief", &["mail.example.com"]);
    need(&db, "eva", "", "sign_in", &["mail.example.com".into()]).unwrap();
    let made = card(&db, &brief, &["mail.example.com"]);
    assert_eq!(discuss(&db, "eva", &brief).unwrap(), json!({"agent":"eva","thread":made,"name":"Brief"}));
    let (text, read) = prompt_block(&db, "eva", &made);
    for part in ["to change \"Brief\"", "Read what is new.", "sign in to mail.example.com", "never add a second one"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(read.contains(&brief), "the model has read the request, so it can change it in one call");
    // The page of a routine is told only in the chat about it. Small models copied it into other plans.
    db.open_conn().unwrap().execute("UPDATE custom_routines SET schedule_kind='page_changes',schedule_on='https://example.com/tenders' WHERE id=?1", [&brief]).unwrap();
    assert!(prompt_block(&db, "eva", &made).0.contains("example.com/tenders"));
    let elsewhere = prompt_block(&db, "eva", "").0;
    assert!(elsewhere.contains("page_changes") && !elsewhere.contains("example.com/tenders"), "{elsewhere}");

    db.delete_thread("eva", &made).unwrap();
    let new = discuss(&db, "eva", &brief).unwrap();
    assert_ne!(new["thread"], made);
    assert_eq!(attached(&db, "eva", new["thread"].as_str().unwrap()), Some(("eva".into(), brief.clone())));
    // A chat that is about nothing hears nothing, apart from the agent's own routines.
    assert!(prompt_block(&db, "forge", "").0.is_empty());
    db.open_conn().unwrap().execute("UPDATE dots SET enabled=0 WHERE id='eva'", []).unwrap();
    assert_eq!(discuss(&db, "eva", &brief).unwrap_err(), "This agent is archived. Restore it in Agents, under Archived.");
    assert!(overview(&db).unwrap()["agents"]["eva"].is_null(), "the pages see that its agent is archived");
    db.open_conn().unwrap().execute("UPDATE dots SET enabled=1 WHERE id='eva'", []).unwrap();
    custom_routines::delete_routine(&db, &brief).unwrap();
    assert!(attached(&db, "eva", new["thread"].as_str().unwrap()).is_none());
    assert_eq!(discuss(&db, "eva", &brief).unwrap_err(), "This routine was deleted.");
}

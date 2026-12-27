use super::*;
use crate::custom_routines::SystemLocalClock;

fn open() -> (tempfile::TempDir, EvaDb) {
    let home = tempfile::tempdir().unwrap();
    let db = EvaDb::open(home.path().join("eva.db")).unwrap();
    (home, db)
}

fn read(args: Value) -> Setup {
    setup_args::read(args).map_err(|w| w.for_model()).unwrap()
}

fn desk() -> Value {
    json!({"team":[
        {"name":"Analyst","role":"Checks each tender","request":"Say which are worth an offer.","after":"Finder"},
        {"name":"Finder","role":"Finds new tenders","request":"List new tenders.","schedule":"weekdays","time":"7:30"}]})
}

fn routine(db: &EvaDb, name: &str) -> CustomRoutineRecord {
    find_routine(db, name).unwrap()
}

fn is_empty(db: &EvaDb) -> bool {
    let left: i64 = db.open_conn().unwrap().query_row("SELECT count(*) FROM setup_making", [], |r| r.get(0)).unwrap();
    left == 0
}

#[test]
fn one_press_makes_every_agent_and_the_link_between_them() {
    let (_home, db) = open();
    let team = read(desk()).normalize(&db, "eva").unwrap();
    let card = team.preview(&db, "eva", &None);
    assert_eq!((&card["team"][0]["place"], &card["team"][1]["hands_to"]), (&json!("Finder"), &json!(["Analyst"])));
    assert_eq!((&card["changes"], &card["was"]), (&json!(false), &json!({})));
    assert_eq!(team.titles(), "Analyst and Finder");
    // What the card keeps is what is made.
    let team: Setup = serde_json::from_str(&serde_json::to_string(&team).unwrap()).unwrap();
    let done = team.apply(&db, "eva", &None, 10, &SystemLocalClock).unwrap();
    let (analyst, finder) = (routine(&db, "Analyst"), routine(&db, "Finder"));
    assert_eq!(analyst.schedule.on.as_deref(), Some(finder.id.as_str()));
    assert!(analyst.enabled && finder.enabled && is_empty(&db));
    assert_ne!(analyst.agent, finder.agent);
    assert_eq!(done["members"][0]["routine"]["after"], "Finder");
    assert!(done["members"][1]["routine"]["next_run_at"].is_string());
    // A second card for the same team makes nothing twice.
    assert!(team.apply(&db, "eva", &None, 10, &SystemLocalClock).unwrap_err().contains("already have a routine named"));
    assert_eq!(custom_routines::count_records(&db).unwrap(), 2);
}

#[test]
fn a_team_that_fails_halfway_leaves_everything_as_it_was() {
    let (_home, db) = open();
    read(json!({"team":[{"name":"Finder","role":"Old job","request":"Old text.","schedule":"daily","time":"09:00"}]}))
        .normalize(&db, "eva").unwrap().apply(&db, "eva", &None, 10, &SystemLocalClock).unwrap();
    let agent = routine(&db, "Finder").agent;
    db.append_message(&agent, "user", "", "A chat that must stay").unwrap();
    let state = || {
        let c = db.open_conn().unwrap();
        let count = |table: &str| c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get::<_, i64>(0)).unwrap();
        let dot = db.get_dot(&agent).unwrap().unwrap();
        let finder = routine(&db, "Finder");
        (["dots", "agent_settings", "custom_routines", "setup_steps", "messages"].map(count), dot.role, finder.prompt, finder.schedule)
    };
    let before = state();
    let mut args = desk();
    args["team"][1]["sites"] = json!(["mail.example.com"]);
    let team = read(args).normalize(&db, "eva").unwrap();
    assert_eq!(team.preview(&db, "eva", &None)["was"]["1"]["request"], "Old text.");
    // The analyst is the last one to be made. Its place is taken by an archived agent.
    db.open_conn().unwrap().execute_batch("CREATE TEMP TABLE one AS SELECT * FROM dots WHERE id='eva'; UPDATE one SET id='analyst',name='Analyst',enabled=0; INSERT INTO dots SELECT * FROM one;").unwrap();
    let kept = state();
    assert!(team.apply(&db, "eva", &None, 10, &SystemLocalClock).is_err());
    assert_eq!(state(), kept);
    assert_eq!((&before.1, &before.2), (&kept.1, &kept.2));
    assert!(is_empty(&db) && db.get_dot("analyst").unwrap().is_some());

    // Too many routines are told before anything is made.
    assert!(read(json!({"team":[{"name":"A","request":"x","schedule":"daily"},{"name":"B","request":"y","after":"A"}]}))
        .normalize(&db, "eva").unwrap().apply(&db, "eva", &None, 2, &SystemLocalClock).unwrap_err().contains("2 more routines"));
    assert_eq!(state(), kept);
}

#[test]
fn eva_removes_a_team_that_it_was_making_when_it_stopped() {
    let (_home, db) = open();
    let team = read(json!({"team":[{"name":"Finder","request":"List.","schedule":"daily","time":"09:00"}]})).normalize(&db, "eva").unwrap();
    team.apply(&db, "eva", &None, 10, &SystemLocalClock).unwrap();
    let c = db.open_conn().unwrap();
    c.execute("INSERT INTO setup_making VALUES('agent',?1),('routine',?2)", [routine(&db, "Finder").agent, routine(&db, "Finder").id]).unwrap();
    settle(&db).unwrap();
    assert!(find_agent(&db, "Finder").is_none() && custom_routines::list_records(&db).unwrap().is_empty() && is_empty(&db));
    // Without a note of unfinished work, nothing is touched.
    team.apply(&db, "eva", &None, 10, &SystemLocalClock).unwrap();
    settle(&db).unwrap();
    assert!(find_agent(&db, "Finder").is_some());
}

#[test]
fn a_team_is_corrected_in_one_message() {
    let (_home, db) = open();
    let wrong = |args: Value| match setup_args::read(args) {
        Ok(team) => team.normalize(&db, "eva").map(|_| ()).unwrap_err().for_model(),
        Err(wrong) => wrong.for_model(),
    };
    let all = wrong(json!({"team":[{"name":"Finder"},{"name":"Analyst","request":"Check."}]}));
    assert!(all.contains("Finder needs request") && all.contains("\"starts_after\":\"Finder\"") && all.contains("Example"), "{all}");
    let circle = wrong(json!({"team":[{"name":"A","request":"x","after":"B"},{"name":"B","request":"y","after":"A"}]}));
    assert!(circle.contains("in a circle"), "{circle}");
    assert!(wrong(json!({"team":[{"name":"A","request":"x","after":"A"},{"name":"B","request":"y","after":"A"}]})).contains("after itself"));
    assert!(wrong(json!({"team":[{"name":"A","request":"x","schedule":"daily"},{"name":"a","request":"y","after":"A"}]})).contains("its own name"));
    assert!(wrong(json!({"team":[{"name":"A","request":"x","schedule":"daily"},{"name":"B","request":"y","after":"Nobody"}]})).contains("no routine named 'Nobody'"));
    // "After another routine" without its name is the member before it.
    let team = read(json!({"team":[{"name":"A","request":"x","schedule":"daily"},{"name":"B","request":"y","schedule":"after_routine"}]}));
    assert_eq!(team.normalize(&db, "eva").unwrap().preview(&db, "eva", &None)["team"][1]["place"], "A");
}

#[test]
fn talking_about_a_team_changes_only_what_was_named() {
    let (_home, db) = open();
    let save = |args: Value| read(args).normalize(&db, "eva").unwrap().apply(&db, "eva", &None, 10, &SystemLocalClock).unwrap();
    save(desk());
    let was = |name: &str| routine(&db, name);
    let (finder, analyst) = (was("Finder"), was("Analyst"));
    save(json!({"team":[{"name":"Finder","request":"","time":"10:15"},{"name":"Writer","request":"Write a letter.","after":"Analyst"}]}));
    assert_eq!(was("Finder").schedule.time.as_deref(), Some("10:15"));
    assert_eq!((was("Finder").prompt, was("Finder").id), (finder.prompt, finder.id.clone()));
    assert_eq!(was("Analyst").schedule, analyst.schedule);
    assert_eq!(was("Writer").schedule.on, Some(analyst.id.clone()));
    // A new order of saved ones is no circle, and a real circle is refused.
    let turned = read(json!({"team":[{"name":"Analyst","schedule":"daily","time":"08:00"},{"name":"Finder","after":"Analyst"}]}));
    turned.normalize(&db, "eva").unwrap().apply(&db, "eva", &None, 10, &SystemLocalClock).unwrap();
    assert_eq!(was("Finder").schedule.on, Some(analyst.id));
    let circle = read(json!({"team":[{"name":"Analyst","after":"Finder"}, {"name":"Writer","time":""}]})).normalize(&db, "eva");
    assert!(circle.unwrap_err().text.contains("Analyst"));
    assert_eq!(custom_routines::count_records(&db).unwrap(), 3);
}

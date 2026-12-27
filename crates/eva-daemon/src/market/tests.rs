use super::*;
use crate::{config::EvaConfig, policy::CapabilityLevel};

const SAMPLE: &str =
    "---\nname: proof-card\ndescription: Check a sample card.\n---\nUse the blue card.";
#[test]
fn starter_skills_work_offline_and_respect_agent_choices() {
    let root = tempfile::tempdir().unwrap();
    let db = EvaDb::open(root.path().join("eva.db")).unwrap();
    let cfg: EvaConfig =
        toml::from_str("[agents.empty]\nkits=[]\n[connectors]\nskills_dirs=[]").unwrap();
    let skills = |id, limit| {
        available_skills(
            &cfg,
            &db,
            id,
            CapabilityLevel::ReadOnly,
            root.path(),
            limit,
            None,
            None,
            false,
        )
    };
    let list = skills("eva", None);
    assert_eq!(starters().len(), 13);
    for (s, p) in starters() {
        let src = list.iter().find(|it| it.name == s.name).unwrap();
        assert_eq!((src.read)(None).unwrap(), p.files["SKILL.md"]);
        assert!((src.read)(Some("../SKILL.md")).is_err());
        assert!(remove(&db, &s.digest, "").is_err());
    }
    assert!(skills("empty", None).is_empty());
    assert!(skills("eva", Some(&[])).is_empty());
    let selected = ["handoff-notes".to_string()];
    assert_eq!(
        available_skills(
            &cfg,
            &db,
            "eva",
            CapabilityLevel::ReadOnly,
            root.path(),
            Some(&selected),
            None,
            None,
            false
        )
        .len(),
        1
    );
}

#[test]
fn an_installed_skill_is_replaced_for_its_agents_with_history_and_undo() {
    let root = tempfile::tempdir().unwrap();
    let db = EvaDb::open(root.path().join("eva.db")).unwrap();
    let act = |action| run(&db, action, "owner");
    let key = install_for_test(&db, SAMPLE);
    let starter = "project-orientation";
    let opts = json!({"tools":{"servers":[],"accounts":[],"skills":[starter, key]}});
    db.open_conn().unwrap()
        .execute("INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('eva',1,'key',0,0,?1)", [opts.to_string()]).unwrap();
    let chosen = || agent_spaces::load(&db, "eva").unwrap().unwrap();
    let digest = || installed(&db).unwrap()[0].digest.clone();
    let open = || act(Action::Inspect { digest: digest() }).unwrap();
    let stamp = |v: &Value| v["stamp"].as_str().unwrap().to_owned();
    let edit = |text: &str| act(Action::Edit { digest: digest(), body: text.into() });
    let text = |color: &str| SAMPLE.replace("blue", color);

    // Only a real change that keeps the name can be previewed. Starters stay as they are.
    assert!(edit(SAMPLE).is_err());
    assert!(edit(&SAMPLE.replace("proof-card", "other-card")).is_err());
    assert!(edit(&format!("{SAMPLE}\npassword: hunter2-example-Zx81")).is_err());
    assert!(act(Action::Edit { digest: starters()[0].0.digest.clone(), body: text("red") }).is_err());

    let swap = |color: &str| {
        let review = edit(&text(color)).unwrap();
        assert_eq!(review["installed"]["digest"], digest());
        act(Action::Replace {
            token: review["token"].as_str().unwrap().into(), digest: digest(),
            stamp: stamp(&review["installed"]), acknowledged: true,
        }).unwrap()
    };
    let review = edit(&text("red")).unwrap();
    let token = review["token"].as_str().unwrap();
    let blocked = |stamp: String, acknowledged| {
        act(Action::Replace { token: token.into(), digest: digest(), stamp, acknowledged }).is_err()
    };
    assert!(blocked(stamp(&review["installed"]), false), "a replacement needs a review");
    assert!(blocked("old".into(), true), "the list of agents changed");
    assert_eq!(open()["files"]["SKILL.md"], SAMPLE);

    let first = swap("red");
    let new_key = first["summary"]["key"].as_str().unwrap().to_owned();
    assert_ne!(new_key, key);
    assert_eq!(chosen().options.tools.unwrap().skills, [starter.to_owned(), new_key]);
    assert_eq!(chosen().revision, 2);
    assert_eq!(open()["files"]["SKILL.md"], text("red"));
    assert_eq!(open()["versions"][0]["files"]["SKILL.md"], SAMPLE);
    assert_eq!(first["summary"]["source"], "Local file (edited)");

    // Undo puts the exact earlier skill back, also for the agent.
    act(Action::Restore { digest: digest(), stamp: stamp(&open()), version: first["undo"].as_i64().unwrap() }).unwrap();
    assert_eq!(chosen().options.tools.unwrap().skills, [starter.to_owned(), key.clone()]);
    assert_eq!(open()["files"]["SKILL.md"], SAMPLE);
    assert_eq!(open()["versions"].as_array().unwrap().len(), 1);

    // Not while an agent works with it.
    db.append_message("eva", "user", "", "Go").unwrap();
    db.open_conn().unwrap().execute("UPDATE messages SET turn_outcome='running'", []).unwrap();
    let version = open()["versions"][0]["id"].as_i64().unwrap();
    assert!(act(Action::Restore { digest: digest(), stamp: stamp(&open()), version }).unwrap_err().contains("busy"));
    assert_eq!(open()["versions"].as_array().unwrap().len(), 1);
    db.open_conn().unwrap().execute("UPDATE messages SET turn_outcome='done'", []).unwrap();

    for color in ["green", "white", "black", "brown", "pink", "gold", "grey"] {
        swap(color);
    }
    assert_eq!(open()["versions"].as_array().unwrap().len(), 5);
    assert_eq!(open()["versions"][0]["files"]["SKILL.md"], text("gold"));
    act(Action::Remove { digest: digest(), stamp: stamp(&open()) }).unwrap();
    let left: i64 = db.open_conn().unwrap()
        .query_row("SELECT COUNT(*) FROM market_skill_versions", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0, "removing a skill also removes its earlier versions");
}

#[test]
fn library_health_counts_results_and_marks_unused_skills_without_removing_them() {
    let root = tempfile::tempdir().unwrap();
    let db = EvaDb::open(root.path().join("eva.db")).unwrap();
    let key = install_for_test(&db, SAMPLE);
    let c = db.open_conn().unwrap();
    let usage = || library_health(&db).unwrap()["items"][0]["usage"].clone();
    assert_eq!(usage()["unused"], false, "a new skill has not had its chance yet");
    c.execute("UPDATE market_skills SET installed_at=date('now','-60 days')", []).unwrap();
    assert_eq!(usage()["unused"], true);
    c.execute("INSERT INTO agent_usage VALUES(date('now','-61 days'),'eva',?1,1,0,0,0)", [&key]).unwrap();
    assert_eq!(usage()["unused"], true);
    // An earlier version of the same skill counts as use.
    let earlier = format!("library-{}-proof-card", "0".repeat(20));
    c.execute("INSERT INTO agent_usage VALUES(date('now','-5 days'),'eva',?1,2,0,0,0)", [&earlier]).unwrap();
    assert_eq!((&usage()["unused"], &usage()["reads"]), (&json!(false), &json!(3)));
    let skills = std::collections::BTreeSet::from([key]);
    for outcome in ["done", "done", "failed", "stopped", "corrected"] {
        crate::agent_usage::skill_results(&db, "eva", &skills, outcome);
    }
    assert_eq!(usage()["results"], json!({"done":2,"failed":1,"stopped":1,"corrected":1}));
    assert_eq!(installed(&db).unwrap().len(), 1);
}

#[test]
fn an_older_library_gains_a_date_and_keeps_its_skills() {
    let root = tempfile::tempdir().unwrap();
    let c = rusqlite::Connection::open(root.path().join("eva.db")).unwrap();
    c.execute_batch("CREATE TABLE market_skills(digest TEXT PRIMARY KEY, name TEXT NOT NULL COLLATE NOCASE UNIQUE,
        summary TEXT NOT NULL, package TEXT NOT NULL)").unwrap();
    let package = Package::single(SAMPLE.into());
    let summary = package.summary(None).unwrap();
    c.execute("INSERT INTO market_skills VALUES (?1,?2,?3,?4)", params![summary.digest, summary.name,
        serde_json::to_string(&summary).unwrap(), serde_json::to_string(&package).unwrap()]).unwrap();
    drop(c);
    let db = EvaDb::open(root.path().join("eva.db")).unwrap();
    assert_eq!(lookup(&db, &summary.digest).unwrap().1.files["SKILL.md"], SAMPLE);
    assert_eq!(library_health(&db).unwrap()["items"][0]["usage"]["unused"], false);
}

#[test]
fn reviewed_documents_require_consent_are_specific_to_an_agent_and_can_be_removed() {
    let root = tempfile::tempdir().unwrap();
    let db = EvaDb::open(root.path().join("eva.db")).unwrap();
    let cfg: EvaConfig = toml::from_str("[connectors]\nskills_dirs=[]").unwrap();
    for invalid in [
        "",
        "---\nname: a/b\ndescription: text\n---\nTest",
        &format!("{SAMPLE}\u{202e}"),
        &format!("{SAMPLE}\n! node .agents/skills/proof-card/scripts/a.mjs"),
        &format!("{SAMPLE}{}", "x".repeat(MAX_TEXT)),
    ] {
        assert!(run(
            &db,
            Action::Paste {
                body: invalid.into()
            },
            "owner"
        )
        .is_err());
    }
    let package = Package::single(SAMPLE.into());
    let review = db.market.preview(&db, package.clone()).unwrap();
    let digest = review["summary"]["digest"].as_str().unwrap();
    let token = review["token"].as_str().unwrap();
    let confirm = |acknowledged| {
        run(
            &db,
            Action::Install {
                token: token.into(),
                digest: digest.into(),
                acknowledged,
            },
            "owner",
        )
    };
    assert!(install(&db, &package, "changed").is_err());
    assert!(confirm(false).is_err());
    assert!(installed(&db).unwrap().is_empty());
    let accepted = confirm(true).unwrap();
    assert!(confirm(true).is_err());
    assert!(install(&db, &package, digest).is_err());
    assert_eq!(lookup(&db, digest).unwrap().1.files["SKILL.md"], SAMPLE);
    let key = accepted["summary"]["key"].as_str().unwrap();
    let selected = vec![key.to_owned()];
    let offered = |prefs: Option<&agent_spaces::Preferences>, manage| {
        available_skills(
            &cfg,
            &db,
            "eva",
            CapabilityLevel::ReadOnly,
            root.path(),
            Some(&selected),
            prefs,
            None,
            manage,
        )
    };
    assert!(offered(None, false).is_empty());
    assert_eq!(offered(None, true).len(), 1);
    let opts = json!({"tools":{"servers":[],"accounts":[],"skills":selected}});
    db.open_conn()
        .unwrap()
        .execute(
            "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('eva',1,'key',0,0,?1)",
            [opts.to_string()],
        )
        .unwrap();
    let prefs = agent_spaces::load(&db, "eva").unwrap().unwrap();
    let list = offered(Some(&prefs), false);
    assert_eq!(list.len(), 1);
    assert!((list[0].read)(Some("scripts/run")).is_err());
    assert_eq!((list[0].read)(None).unwrap(), SAMPLE);
    let check = || {
        run(
            &db,
            Action::Inspect {
                digest: digest.into(),
            },
            "owner",
        )
        .unwrap()
    };
    let first = check();
    let c = db.open_conn().unwrap();
    c.execute("INSERT INTO agent_usage VALUES(date('now'),'eva',?1,3,0,0,0),(date('now','-90 days'),'eva',?1,5,0,0,0)",[key]).unwrap();
    let health = library_health(&db).unwrap();
    assert_eq!(health["items"].as_array().unwrap().len(), 1);
    let status = &health["items"][0]["usage"];
    assert_eq!(status["agents"], first["agents"]);
    assert_eq!(status["agents"].as_array().unwrap().len(), 1);
    assert_eq!(status["reads"], 3);
    assert!(status["bytes"].as_u64().unwrap() > SAMPLE.len() as u64);
    assert!(!health.to_string().contains("blue card"));
    assert!(remove(&db, digest, &Use::default().stamp().unwrap()).is_err());
    remove(&db, digest, first["stamp"].as_str().unwrap()).unwrap();
    assert!(library_health(&db).unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!((list[0].read)(None).is_err());
    assert!(offered(Some(&prefs), false).is_empty());
    install(&db, &package, digest).unwrap();
    let refreshed = agent_spaces::load(&db, "eva").unwrap().unwrap();
    assert_eq!(refreshed.revision, 2);
    assert!(offered(Some(&refreshed), false).is_empty());
}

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
            false,
        )
    };
    let list = skills("eva", None);
    assert_eq!(starters().len(), 12);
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
            false
        )
        .len(),
        1
    );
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
            manage,
        )
    };
    assert!(offered(None, false).is_empty());
    assert_eq!(offered(None, true).len(), 1);
    let opts = json!({"tools":{"servers":[],"accounts":[],"skills":selected}});
    db.open_conn()
        .unwrap()
        .execute(
            "INSERT INTO agent_settings VALUES ('eva',1,'key',0,0,?1)",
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

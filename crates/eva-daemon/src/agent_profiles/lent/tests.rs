use super::*;

const SAVED: &str = "vp_66666666666666666666666666666666";

struct Home(PathBuf, EvaDb);

impl Home {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("eva lent {}", Uuid::new_v4().simple()));
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        Self(dir, db)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn model(lane: &Lane) -> &str {
    let LaneKind::Codex { model, .. } = &lane.kind else { panic!("another kind of lane") };
    model
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_can_pick_the_model_and_the_level_of_a_sign_in() {
    let home = Home::new();
    let (cfg, db) = (EvaConfig::default(), &home.1);
    made_up::install(db, "subject");
    seed_test(db, SAVED, AGENT, "chatgpt", "subject");
    let lent = Lent::take(&cfg, db, SAVED).await.unwrap();
    for (chosen, expected, level) in [
        ("", "", ""),
        ("demo-small", "demo-small", ""),
        ("demo-small:low", "demo-small", "low"),
        ("demo-small:default", "demo-small", ""),
        ("thinking:high", "", "high"),
    ] {
        let lane = lent.lane(chosen).unwrap();
        assert_eq!((model(&lane), lane.limits.thinking_level.as_str()), (expected, level), "{chosen}");
        assert_eq!(lane.id.split('/').next(), Some(SAVED));
    }
    assert!(lent.lane("../other").is_err());
    // A saved sign-in stays as it is while a message uses it.
    assert!(in_use(db, SAVED));
    drop(lent);
    assert!(!in_use(db, SAVED));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_account_behind_a_saved_sign_in_gets_no_message() {
    let home = Home::new();
    let (cfg, db) = (EvaConfig::default(), &home.1);
    made_up::install(db, "somebody-else");
    seed_test(db, SAVED, AGENT, "chatgpt", "subject");
    assert_eq!(Lent::take(&cfg, db, SAVED).await.err().as_deref(), Some(CHANGED));
    assert_eq!(lookup(db, SAVED).unwrap().state, "changed");
    assert!(lane(&cfg, db, SAVED).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_answers_when_nothing_else_is_set_up() {
    let home = Home::new();
    let (cfg, db) = (EvaConfig::default(), &home.1);
    let dir = made_up::install(db, "subject");
    let first = |cfg: &EvaConfig| crate::local::native_lanes(cfg, db).first().map(|lane| lane.id.clone());
    // Nobody said yet that the program has a sign-in.
    assert_eq!(first(&cfg), None);
    host::note(&dir.join("codex"), host::SignIn::Yes);
    assert_eq!(first(&cfg).as_deref(), Some(USUAL));
    seed_test(db, SAVED, AGENT, "chatgpt", "subject");
    set_preferred_profile(db, SAVED, "owner").unwrap();
    assert_eq!(first(&cfg).as_deref(), Some(SAVED));

    let own: EvaConfig = toml::from_str("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"http://127.0.0.1:8080/v1\"\nmodel = \"demo\"").unwrap();
    assert_eq!(first(&own).as_deref(), Some("desk"));
    let mut broken = own.clone();
    broken.lanes[0].enabled = false;
    assert!(crate::local::native_lanes(&broken, db).iter().all(|l| !l.enabled));
    broken.lanes[0].enabled = true;
    broken.lanes[0].api_key_env = "DEMO_KEY".into();
    broken.resolve_lane_keys_with(|_| None, &eva_plugins::MemoryVault::new());
    assert_eq!(first(&broken), None, "a missing model key must not enlist the signed-in subscription");
    let mut collision = own.clone();
    collision.lanes[0].id = "codex".into();
    collision.lanes[0].enabled = false;
    assert!(crate::local::named_native_lane(&collision, db, "lane:codex:high").is_err());
    assert!(crate::work_sessions::chosen_lanes(&collision, db, "lane:codex").is_err());
    // It can still be chosen by name, for a message or for good.
    let named = |choice: &str| crate::local::named_native_lane(&own, db, choice).unwrap();
    assert_eq!(model(&named("lane:codex/demo-small:low")), "demo-small");
    assert_eq!(named("lane:codex:high").limits.thinking_level, "high");
    let default = json!({"local":{"eva":{"default_preset":format!("lane:{SAVED}/demo-small")}}}).to_string();
    db.open_conn().unwrap().execute(
        "INSERT INTO settings (key, value, updated_at, updated_by) VALUES ('harness.defaults', ?1, '', 'test')", [default],
    ).unwrap();
    assert_eq!(first(&own), Some(format!("{SAVED}/demo-small")));
    let preset = eva_helpers::presets::Preset {
        name: "daily".into(), primary: "desk".into(), worker: None, routes: Default::default(),
    };
    use eva_helpers::presets::{update, Change};
    update(&db.data_dir(), Change::Add { preset }, |_| Ok(())).unwrap();
    update(&db.data_dir(), Change::Use { name: "daily".into() }, |_| Ok(())).unwrap();
    let lanes = crate::work_sessions::native_chat_default_lanes(&own, db).unwrap();
    assert_eq!(lanes[0].id, format!("{SAVED}/demo-small"), "the chosen sign-in must not be replaced by a preset");
}

#[test]
fn a_question_without_tools_goes_to_a_sign_in_when_the_lane_before_it_is_down() {
    let home = Home::new();
    let (mut cfg, db) = (EvaConfig::default(), &home.1);
    let dir = made_up::install(db, "subject");
    cfg.lanes = toml::from_str::<EvaConfig>("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"demo\"").unwrap().lanes;
    let mut lanes = cfg.ready_lanes();
    lanes.push(lane(&cfg, db, "codex/demo-small").unwrap());
    let purpose = crate::router::ModelPurpose::Compaction;
    let ask = |lanes: &[Lane]| crate::router::chat_with_lanes(lanes, "eva", purpose, "Be brief.", &[], "Sum it up", &|_, _, _| {}, 256);
    let reply = ask(&lanes);
    assert_eq!((reply.content.as_str(), reply.model_used.as_str()), ("A made-up answer.", "demo-small"));
    assert_eq!(made_up::asked(&dir), [("demo-small".to_owned(), "low".to_owned())]);
}

#[test]
fn only_codex_sign_ins_are_lent() {
    let home = Home::new();
    let db = &home.1;
    seed_test(db, SAVED, "claude", "claude.ai", "subject");
    let view = lookup(db, SAVED).unwrap().view(&EvaConfig::default(), db, &conn(db).unwrap()).unwrap();
    assert_eq!(view["native"], false);
    assert!(lane(&EvaConfig::default(), db, SAVED).is_err());
    let options = sign_in_options(&EvaConfig::default());
    assert_eq!((&options["codex"]["native"], &options["claude"]["native"], &options["agy"]["native"]), (&json!(true), &json!(false), &json!(false)));
}

#[test]
fn lent_codex_lane_defaults_to_600s_silence() {
    let home = Home::new();
    let (cfg, db) = (EvaConfig::default(), &home.1);
    made_up::install(db, "subject");
    seed_test(db, SAVED, AGENT, "chatgpt", "subject");
    let resolved = lane(&cfg, db, SAVED).unwrap();
    assert_eq!(resolved.limits.timeout_secs, 600);
}

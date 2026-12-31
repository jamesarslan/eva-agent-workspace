use super::*;
use crate::db::EvaDb;

/// The options as Eva 0.24.1 reads them. Never add a field here: that version is out, and it shows
/// no agent at all when one of them has a name it does not know. A new choice belongs in `COLUMNS`.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(dead_code)]
struct Older {
    color: String,
    avatar: String,
    portrait: String,
    pinned: bool,
    style: OlderStyle,
    project: String,
    model: OlderModel,
    fallbacks: Vec<OlderModel>,
    worker_model: OlderModel,
    context_window: usize,
    screen: OlderScreen,
    machine: String,
    remote_computer: String,
    remote_folder: String,
    remote_inventory: bool,
    tools: Option<OlderTools>,
    shared_memory: bool,
    recall: bool,
    disable_learning: bool,
    ask_changes: bool,
    full: bool,
    full_projects: Vec<String>,
    workers: u8,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(dead_code)]
struct OlderModel {
    engine: String,
    profile: String,
    model: String,
    effort: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct OlderTools {
    accounts: Vec<String>,
    servers: Vec<String>,
    skills: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OlderStyle {
    #[default]
    Default,
    Concise,
    Technical,
    Teacher,
    Creative,
    Friendly,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OlderScreen {
    #[default]
    Off,
    Browser,
    Desktop,
}

const STYLES: [Style; 6] = [Style::Default, Style::Concise, Style::Technical, Style::Teacher, Style::Creative, Style::Friendly];
const SCREENS: [Screen; 3] = [Screen::Off, Screen::Browser, Screen::Desktop];
const COMPUTERS: [OtherComputers; 3] = [OtherComputers::Off, OtherComputers::Look, OtherComputers::Work];

/// Every choice made, and none of them the one an agent starts with. All fields are named, so a new
/// one must be written here before this compiles.
fn every_choice(style: Style, screen: Screen, computers: OtherComputers) -> Options {
    let model = || Model { engine: "harness".into(), profile: "shared:demo".into(), model: "lane:demo".into(), effort: "high".into() };
    Options {
        color: "#112233".into(),
        avatar: "fox".into(),
        portrait: "demo".into(),
        pinned: true,
        style,
        project: "p_demo".into(),
        model: model(),
        local_model_only: true,
        fallbacks: vec![model()],
        worker_model: model(),
        offer_worker: true,
        hosted_dream: true,
        dream_mode: dream::Mode::Muse,
        context_window: 32_000,
        screen,
        machine: "gpu-box".into(),
        keep_signins: true,
        remote_computer: "gpu-box".into(),
        remote_folder: "/home/user/demo".into(),
        remote_inventory: true,
        other_computers: Some(computers),
        tools: Some(NativeScope { accounts: vec!["a".into()], servers: vec!["b".into()], skills: vec!["c".into()] }),
        internet: false,
        shared_memory: true,
        recall: true,
        disable_learning: true,
        ask_changes: true,
        full: true,
        full_projects: vec!["p_demo".into()],
        workers: 2,
    }
}

fn agent(c: &Connection, id: &str, options: &str) {
    c.execute(
        "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES(?1,1,?1,0,0,?2)",
        [id, options],
    )
    .unwrap();
}

fn saved_json(c: &Connection, id: &str) -> String {
    c.query_row("SELECT options FROM agent_settings WHERE dot_id=?1", [id], |r| r.get(0)).unwrap()
}

fn options(c: &Connection, id: &str) -> Options {
    super::super::read(c, id).unwrap().unwrap().options
}

#[test]
fn eva_0_24_1_reads_every_agent_and_leaves_the_later_choices_alone() {
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    let c = db.open_conn().unwrap();
    agent(&c, "eva", "{}");
    for style in STYLES {
        for screen in SCREENS {
            for computers in COMPUTERS {
                let chosen = every_choice(style, screen, computers);
                change(&c, "eva", &chosen).unwrap();
                if let Err(why) = serde_json::from_str::<Older>(&saved_json(&c, "eva")) {
                    panic!("0.24.1 refuses this agent, and then all of them: {why}");
                }
                assert_eq!(json!(options(&c, "eva")), json!(chosen));
            }
        }
    }
    // 0.24.1 saves the agent again: its own JSON, and no word about the other columns.
    let edited = saved_json(&c, "eva").replace("#112233", "#445566");
    c.execute("UPDATE agent_settings SET options=?1,revision=revision+1 WHERE dot_id='eva'", [edited]).unwrap();
    let now = options(&c, "eva");
    assert_eq!(now.color, "#445566");
    assert!(!now.internet && now.keep_signins && now.other_computers == Some(OtherComputers::Work));
}

#[test]
fn choices_that_a_test_version_left_in_the_json_move_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("eva.db");
    let db = EvaDb::open(path.clone()).unwrap();
    let c = db.open_conn().unwrap();
    agent(&c, "eva", r##"{"color":"#112233","internet":false,"keep_signins":true,"other_computers":"look"}"##);
    agent(&c, "forge", r#"{"keep_signins":false}"#);
    agent(&c, "scout", "{}");
    agent(&c, "broken", "not json");
    for _ in 0..2 {
        let db = EvaDb::open(path.clone()).unwrap();
        let c = db.open_conn().unwrap();
        let now = options(&c, "eva");
        assert!(!now.internet && now.keep_signins && now.other_computers == Some(OtherComputers::Look));
        assert_eq!(now.color, "#112233");
        for id in ["eva", "forge", "scout"] {
            assert!(serde_json::from_str::<Older>(&saved_json(&c, id)).is_ok(), "{id}: {}", saved_json(&c, id));
        }
        let untouched = options(&c, "scout");
        assert!(untouched.internet && !untouched.keep_signins && untouched.other_computers.is_none());
        assert_eq!(saved_json(&c, "broken"), "not json");
    }
}

#[test]
fn a_word_of_a_later_eva_about_other_computers_allows_nothing_here() {
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    let c = db.open_conn().unwrap();
    agent(&c, "eva", "{}");
    c.execute("UPDATE agent_settings SET other_computers='a later word'", []).unwrap();
    assert!(options(&c, "eva").other_computers == Some(OtherComputers::Off));
}

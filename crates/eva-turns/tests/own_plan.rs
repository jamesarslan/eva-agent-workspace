//! Turns with Eva's own sign-in to a ChatGPT plan, against a made-up provider on this computer.

#[path = "../../eva-model-api/tests/fake/mod.rs"]
mod fake;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use eva_harness::{ApprovalGate, HarnessConfig, Session, Workspace};
use eva_router::{Lane, ModelPurpose, RouteRequest};
use eva_turns::plan::sign_in::{Accounts, Place};
use eva_turns::{
    ask_sign_in, hosted_effort, lane_levels, plan, run_turn, takes_pdf, takes_pictures, ContextWindowStore, LaneModelOptions, ToolRole,
    TurnRequest, WindowSource,
};
use fake::{text, Fake, Reply};
use serde_json::{json, Value};

/// A data folder with one account that is signed in at `fake`.
struct Data(tempfile::TempDir);

const NEVER: u64 = 4_102_444_800;

impl Data {
    fn new(fake: &Fake, id: &str, change: impl FnOnce(&mut Value)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let place = fake.url.trim_end_matches("/v1");
        let folder = dir.path().join(plan::sign_in::FOLDER);
        std::fs::create_dir_all(&folder).unwrap();
        let mut record = json!({
            "issuer": place, "client_id": "oaiapp_demo", "subject": "user-demo", "email": "person@example.com", "added": 1,
            "scopes": ["openid", "chatgpt.tokens.use.direct"], "plan_used": true,
            "tokens": { "access": "demo-token", "renewal": "demo-renewal", "ends": NEVER },
        });
        change(&mut record);
        std::fs::write(folder.join(format!("{id}.json")), record.to_string()).unwrap();
        plan::use_accounts(dir.path(), Accounts::new(&folder, Place::made_up(place).unwrap()));
        Self(dir)
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn lane(&self, model: &str) -> Lane {
        let account = plan::accounts(self.path()).list().unwrap().remove(0);
        plan::lane(self.path(), &account, model)
    }
}

fn work(data: &Data) -> PathBuf {
    let dir = data.path().join("work");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn turn(data: &Data, lane: Lane) -> Result<String, String> {
    let request = TurnRequest {
        lanes: std::slice::from_ref(&lane),
        purpose: ModelPurpose::Reasoning,
        workspace: Workspace::new(work(data)).unwrap(),
        role: ToolRole::ReadOnly,
        harness_config: HarnessConfig::default(),
        user_input: "Which colour is the door?".into(),
        images: Vec::new(),
        lane_options: LaneModelOptions::default(),
        extra_tools: Vec::new(),
        extra_skills: Vec::new(),
    };
    let mut session = Session::create(data.path().join("chats").join(&lane.id), "s1").unwrap();
    let store = ContextWindowStore::in_memory();
    let done = run_turn(request, &mut session, &store, &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |_| {});
    done.map(|done| done.turn.answer).map_err(|failure| failure.model_notice().unwrap_or_default().into_owned())
}

fn blue() -> Vec<Reply> {
    vec![Reply::Says(vec![text("Blue.")])]
}

#[test]
fn a_plan_answers_with_the_model_and_the_level_of_the_lane() {
    let fake = Fake::plan_plays(blue());
    let data = Data::new(&fake, "00000000000a", |_| {});
    let mut lane = data.lane("gpt-demo-small");
    assert_eq!((lane.id.as_str(), lane.label.as_str()), ("cg_00000000000a/gpt-demo-small", "gpt-demo-small (person@example.com)"));
    lane.limits.thinking_level = "high".into();
    assert_eq!(turn(&data, lane).unwrap(), "Blue.");
    let body = fake.bodies().remove(0);
    assert_eq!((&body["model"], &body["store"], &body["stream"]), (&json!("gpt-demo-small"), &json!(false), &json!(true)));
    assert_eq!(fake.seen().refused, Vec::<String>::new());
}

#[test]
fn without_a_model_the_first_one_answers_that_openai_lists_for_the_plan() {
    let fake = Fake::plan_plays(blue());
    let data = Data::new(&fake, "00000000000b", |_| {});
    assert_eq!(turn(&data, data.lane("")).unwrap(), "Blue.");
    assert_eq!(fake.bodies()[0]["model"], json!("gpt-demo"));
    assert_eq!(fake.bodies()[0]["reasoning"]["effort"], "high");
    assert_eq!(plan::listed("00000000000b"), ["gpt-demo", "gpt-demo-small"]);

    // What the list says about the model counts.
    let mut lane = data.lane("gpt-demo");
    assert_eq!(lane_levels(&lane), vec!["low", "high"]);
    assert_eq!(hosted_effort(&lane, "gpt-demo").level, "high");
    lane.limits.thinking_level = "default".into();
    assert_eq!(hosted_effort(&lane, "gpt-demo").usual, "low");
    assert_eq!((takes_pictures(&lane), takes_pictures(&data.lane("gpt-demo-small")), takes_pdf(&lane)), (Some(true), None, false));
    let window = |model| {
        LaneModelOptions::default().context_for(&data.lane(model), model, &Default::default(), &ContextWindowStore::in_memory()).window
    };
    assert_eq!((window("gpt-demo").source, window("gpt-demo-small").source), (WindowSource::Limit, WindowSource::Limit));
}

#[test]
fn a_model_that_the_plan_does_not_have_is_not_asked_for() {
    let fake = Fake::plan_plays(Vec::new());
    let data = Data::new(&fake, "00000000000c", |_| {});
    assert_eq!(turn(&data, data.lane("gpt-gone")).unwrap_err(), "This ChatGPT plan has no model \"gpt-gone\" now. Choose another one.");
    assert!(fake.bodies().is_empty());
}

/// What the check of the model order says about a lane.
fn reachable(lane: Lane) -> bool {
    eva_router::Router::new(vec![lane]).probe_all()[0].reachable
}

#[test]
fn an_account_that_cannot_answer_says_why() {
    let fake = Fake::plan_plays(Vec::new());
    let out = Data::new(&fake, "00000000000d", |record| record["tokens"] = Value::Null);
    let off = Data::new(&fake, "00000000000e", |record| record["scopes"] = json!(["openid"]));
    for (data, says) in [(&out, "sign-in has ended"), (&off, "may not use its plan")] {
        for model in ["", "gpt-demo"] {
            let why = turn(data, data.lane(model)).unwrap_err();
            assert!(why.contains(says), "{why}");
        }
        assert!(plan::ready(data.path()).is_empty());
        assert!(!reachable(data.lane("gpt-demo")), "the model order does not count on it");
    }
    assert!(fake.bodies().is_empty() && fake.seen().lists == 0);
}

#[test]
fn a_used_up_plan_ends_in_one_sentence() {
    let spent = json!({ "error": { "code": "subscription_sharing_usage_limit_exceeded", "message": "no" } });
    let fake = Fake::plan(move |_, _| Reply::Refuses(429, "", spent.clone()));
    let data = Data::new(&fake, "00000000000f", |_| {});
    let why = turn(&data, data.lane("gpt-demo")).unwrap_err();
    assert!(why.contains("ChatGPT plan") && !why.contains("subscription_sharing") && !why.contains('{'), "{why}");
    assert_eq!(fake.bodies().len(), 1, "a used-up plan is not asked again");
}

#[test]
fn a_question_without_tools_goes_the_same_way() {
    let fake = Fake::plan_plays(blue());
    let data = Data::new(&fake, "0000000000aa", |_| {});
    assert!(reachable(data.lane("gpt-demo")));
    let request = RouteRequest { system_prompt: "Be short.", user_msg: "Which colour?", history: &[], purpose: ModelPurpose::Reasoning, dot_name: "eva", max_tokens: 1_000 };
    assert_eq!(ask_sign_in(&data.lane("gpt-demo"), &request).unwrap(), ("gpt-demo".into(), "Blue.".into()));
}

#[test]
fn only_a_name_of_eva_leads_to_an_account() {
    assert_eq!(plan::id(&plan::name("0123456789ab")), Some("0123456789ab"));
    assert_eq!(plan::id("cg_../../secrets"), None, "path traversal");
    for name in ["codex", "cg_", "cg_0123456789AB", "vp_0123456789ab"] {
        assert_eq!(plan::id(name), None, "{name}");
    }
}

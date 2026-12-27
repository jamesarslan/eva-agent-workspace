//! Turns with a model of Anthropic or OpenAI itself, against made-up services on this computer that
//! check what they get.

#[path = "../../eva-model-api/tests/fake/mod.rs"]
mod fake;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use eva_harness::{ApprovalGate, HarnessConfig, ImageRef, Session, Workspace};
use eva_router::{Lane, LaneKind, LaneLimits, ModelPurpose};
use eva_turns::{learn_facts, pdf_text_path, run_turn, ContextWindowStore, LaneModelOptions, ModelFacts, ToolRole, TurnRequest};
use fake::{text, Fake, Reply};
use serde_json::{json, Value};

const ANTHROPIC: &str = "https://api.anthropic.com/v1";
const OPENAI: &str = "https://api.openai.com/v1";
const PDF: &[u8] = b"%PDF-1.4 demo";

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("eva-own-api-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The model `model` of the service at `address`, which `fake` plays. A lane behind Eva's relay
/// looks the same, so nothing here goes to the service itself.
fn lane(fake: &Fake, address: &str, model: &str) -> Lane {
    let kind = LaneKind::OpenAi { base_url: fake.url.clone(), model: model.into(), api_key: "demo-key".into(), service: address.into() };
    let limits = LaneLimits { timeout_secs: 10, max_output_tokens: None, thinking_level: "xhigh".into(), ..Default::default() };
    Lane { id: "own".into(), label: "Own".into(), enabled: true, kind, purposes: Vec::new(), limits, read_only: true }
}

/// Asks about a PDF and gives the answer.
fn turn(folder: &Path, lane: Lane) -> String {
    try_turn(folder, lane, true).unwrap()
}

fn try_turn(folder: &Path, lane: Lane, with_file: bool) -> Result<String, String> {
    let path = folder.join("plan.pdf");
    std::fs::write(&path, PDF).unwrap();
    std::fs::write(pdf_text_path(&path), "--- Page 1 ---\nThe door is blue.\n").unwrap();
    let request = TurnRequest {
        lanes: &[lane],
        purpose: ModelPurpose::Reasoning,
        workspace: Workspace::new(folder).unwrap(),
        role: ToolRole::ReadOnly,
        harness_config: HarnessConfig::default(),
        user_input: "What does the plan say?".into(),
        images: if with_file { vec![ImageRef { path, mime: eva_harness::PDF.into(), name: "plan.pdf".into(), pages: Some(1) }] } else { Vec::new() },
        lane_options: LaneModelOptions::default(),
        extra_tools: Vec::new(),
        extra_skills: Vec::new(),
    };
    let mut session = Session::create(folder.join("chats"), "s1").unwrap();
    let store = ContextWindowStore::for_turns(folder.join("state"));
    let done = run_turn(request, &mut session, &store, &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |_| {});
    done.map(|done| done.turn.answer).map_err(|failure| failure.to_string())
}

/// What Anthropic says about its models.
fn learn_list() {
    let five = ["low", "medium", "high", "xhigh", "max"].map(String::from).to_vec();
    let large = ModelFacts {
        context: Some(1_000_000), answer: Some(128_000), efforts: Some(five), pdfs: Some(true), adaptive: Some(true), ..Default::default()
    };
    let plain = ModelFacts { pdfs: Some(false), ..Default::default() };
    let dated = ModelFacts { answer: Some(8_000), ..large.clone() };
    learn_facts(ANTHROPIC, vec![("demo-model".into(), large), ("plain-model".into(), plain), ("dated-model-20261001".into(), dated)]);
}

/// The last message of a person in a request.
fn asked(body: &Value) -> String {
    let messages = body["messages"].as_array().or(body["input"].as_array()).unwrap();
    messages.iter().rfind(|message| message["role"] == "user").unwrap()["content"].to_string()
}

#[test]
fn a_level_a_long_answer_and_a_pdf_reach_the_service_in_its_own_words() {
    learn_list();
    let says = || vec![Reply::Says(vec![text("Blue.")])];
    let claude = Fake::relayed_claude_plays(says());
    assert_eq!(turn(&Folder::new().0, lane(&claude, ANTHROPIC, "demo-model")), "Blue.");
    let body = claude.bodies().remove(0);
    assert_eq!((&body["output_config"]["effort"], &body["max_tokens"]), (&json!("xhigh"), &json!(64_000)));
    assert!(asked(&body).contains("application/pdf") && !asked(&body).contains("The door is blue"), "{body}");

    // OpenAI lists only names. What Eva knows about the kind of model counts.
    let gpt = Fake::gpt_plays(says());
    assert_eq!(turn(&Folder::new().0, lane(&gpt, OPENAI, "gpt-6-demo")), "Blue.");
    let body = gpt.bodies().remove(0);
    assert_eq!((&body["reasoning"]["effort"], &body["max_output_tokens"]), (&json!("xhigh"), &json!(64_000)));
    assert!(asked(&body).contains("data:application/pdf;base64,") && !asked(&body).contains("The door is blue"), "{body}");
}

#[test]
fn nobody_asks_for_a_longer_answer_than_the_model_can_write() {
    learn_list();
    for (model, set, asked) in [("demo-model", Some(200_000), 128_000), ("demo-model", Some(9_000), 9_000), ("dated-model", None, 8_000)] {
        let fake = Fake::relayed_claude_plays(vec![Reply::Says(vec![text("Blue.")])]);
        let mut lane = lane(&fake, ANTHROPIC, model);
        lane.limits.max_output_tokens = set;
        turn(&Folder::new().0, lane);
        assert_eq!(fake.bodies()[0]["max_tokens"], json!(asked), "{model} {set:?}");
    }
}

#[test]
fn a_model_of_openai_without_thinking_may_write_as_long_as_it_can() {
    // OpenAI lists only names, and refuses a request for more than its model can write.
    let known = [
        ("gpt-4.1", 32_000), ("gpt-4.1-mini-2025-04-14", 32_000), ("gpt-4o", 16_384), ("gpt-4o-mini", 16_384), ("gpt-4o-2024-11-20", 16_384),
        // The first one of its kind writes less, and of others nothing is known.
        ("gpt-4o-2024-05-13", 2_048), ("chatgpt-demo", 2_048),
    ];
    for (model, asked) in known {
        let fake = Fake::gpt_plays(vec![Reply::Says(vec![text("Blue.")])]);
        let mut lane = lane(&fake, OPENAI, model);
        lane.limits.thinking_level = String::new();
        lane.limits.thinking_headroom_tokens = 0;
        turn(&Folder::new().0, lane);
        assert_eq!(fake.bodies()[0]["max_output_tokens"], json!(asked), "{model}");
    }
}

#[test]
fn too_many_bytes_do_not_make_the_window_of_a_model_smaller() {
    learn_list();
    let refused = json!({ "error": { "type": "request_too_large", "message": "Request exceeds the maximum size" } });
    let plays = || vec![Reply::Refuses(413, "", refused.clone()), Reply::Says(vec![text("Blue.")])];
    for (address, model, fake) in
        [(ANTHROPIC, "demo-model", Fake::relayed_claude_plays(plays())), (OPENAI, "gpt-6-demo", Fake::gpt_plays(plays()))]
    {
        let folder = Folder::new();
        assert_eq!(turn(&folder.0, lane(&fake, address, model)), "Blue.");
        let bodies = fake.bodies();
        assert!(asked(&bodies[0]).contains("application/pdf") && asked(&bodies[1]).contains("The door is blue"), "{address}");
        let room = |body: &Value| body["max_tokens"].as_u64().or(body["max_output_tokens"].as_u64());
        assert_eq!((room(&bodies[1]), &bodies[1]["tools"]), (Some(64_000), &bodies[0]["tools"]), "{address}");
        let learned = std::fs::read_to_string(folder.0.join("state/lane-context-windows.json")).unwrap_or_default();
        assert!(!learned.contains(model), "{learned}");
    }
    // Without a file the same request would only be refused again.
    let fake = Fake::relayed_claude_plays(plays());
    let told = try_turn(&Folder::new().0, lane(&fake, ANTHROPIC, "demo-model"), false).unwrap_err();
    assert!(told.contains("too large for one request") && fake.bodies().len() == 1, "{told}");
}

#[test]
fn a_model_without_pdfs_gets_their_text() {
    let refused = json!({ "error": { "type": "invalid_request_error", "message": "This model does not support PDF files." } });
    let plays = || vec![Reply::Refuses(400, "", refused.clone()), Reply::Says(vec![text("Blue.")])];
    for (address, fake) in [(ANTHROPIC, Fake::relayed_claude_plays(plays())), (OPENAI, Fake::gpt_plays(plays()))] {
        assert_eq!(turn(&Folder::new().0, lane(&fake, address, "small-model")), "Blue.");
        let asked: Vec<String> = fake.bodies().iter().map(asked).collect();
        assert!(asked[0].contains("application/pdf") && !asked[1].contains("application/pdf"), "{address}");
        assert!(asked[1].contains("The door is blue"), "{address} {}", asked[1]);
    }
    // One that says so in its list does not get the file at all.
    learn_list();
    let fake = Fake::relayed_claude_plays(vec![Reply::Says(vec![text("Blue.")])]);
    assert_eq!(turn(&Folder::new().0, lane(&fake, ANTHROPIC, "plain-model")), "Blue.");
    assert!(asked(&fake.bodies()[0]).contains("The door is blue"));
}

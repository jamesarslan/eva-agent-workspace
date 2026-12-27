//! The effort level that a saved connection to a person's own server really gets, through Eva's relay.
use super::*;
use crate::fake_model;
use eva_harness::{ApprovalGate, HarnessConfig, Session, Workspace};
use eva_turns::{run_turn, ContextWindowStore, LaneModelOptions, ToolRole, TurnRequest};

/// Save a connection with this level, run one turn of Eva Native with it and return the levels
/// that arrived at the server.
async fn levels_of_a_turn(saved: &str, refuses: Option<u16>) -> Vec<Option<String>> {
    let scratch = Scratch::new();
    let (mut accounts, _) = scratch.accounts(0);
    // The one that asks real servers. Here that is only the one on loopback.
    Arc::get_mut(&mut accounts).unwrap().provider = Arc::new(OpenRouter);
    let (base_url, levels) = fake_model::start_with_levels(refuses);
    let rec = crate::local::SharedProviderRecord {
        account_id: None, id: Uuid::new_v4().simple().to_string(), label: "Local".into(),
        provider: "openai_compat".into(), model: "demo-model".into(), base_url, vault_slot: String::new(),
        reasoning_effort: saved.into(), created_at: String::new(), keyless: true, enabled: true,
    };
    crate::local::save_shared_provider(&accounts.db, "owner", &rec, "", false, false).unwrap();
    let bridge = Bridge::chat(accounts, &format!("shared:{}", rec.id), crate::config::ChatEngine::Harness).await.unwrap();
    bridge.pin_native_chat().unwrap();
    let lane = crate::local::bridge_lane(&bridge);
    let folder = scratch.0.clone();
    let answer = tokio::task::spawn_blocking(move || {
        let request = TurnRequest {
            lanes: &[lane],
            purpose: ModelPurpose::Reasoning,
            workspace: Workspace::new(&folder).unwrap(),
            role: ToolRole::ReadOnly,
            harness_config: HarnessConfig::default(),
            user_input: "Hello".into(),
            images: Vec::new(),
            lane_options: LaneModelOptions::default(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        };
        run_turn(
            request,
            &mut Session::create(folder.join("chats"), "s1").unwrap(),
            &ContextWindowStore::for_turns(folder.join("state")),
            &mut ApprovalGate::allow_all(),
            &std::sync::atomic::AtomicBool::new(false),
            &mut |_| {},
        )
        .map(|outcome| outcome.turn.answer)
    });
    assert_eq!(answer.await.unwrap().unwrap(), "Done.");
    let levels = levels.lock().unwrap().clone();
    levels
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_local_connection_thinks_at_high_unless_the_owner_chose_a_level() {
    for (saved, sent) in [
        ("", Some("high")),
        ("auto", Some("high")),
        ("medium", Some("medium")),
        ("low", Some("low")),
        ("high", Some("high")),
        ("max", Some("xhigh")),
        ("default", None),
    ] {
        assert_eq!(levels_of_a_turn(saved, None).await, [sent.map(str::to_string)], "{saved}");
    }
}

#[test]
fn thinking_deeply_uses_the_highest_level_a_local_server_takes() {
    let (url, _levels) = fake_model::start_with_levels(None);
    let lane = |thinking: &str| eva_router::Lane {
        id: "desk".into(),
        label: "Desk".into(),
        enabled: true,
        kind: eva_router::LaneKind::OpenAi {
            base_url: url.clone(), model: "demo-model".into(), api_key: String::new(), service: String::new(),
        },
        purposes: Vec::new(),
        limits: eva_router::LaneLimits { thinking_level: thinking.into(), ..Default::default() },
        read_only: false,
    };
    let deepest = |thinking: &str| eva_helpers::deepest(&lane(thinking));
    // Before the server said anything, the model's own level is all Eva can request.
    assert_eq!((deepest(""), deepest("high")), (Some("default"), None));
    eva_turns::ask_server(&url, "demo-model");
    assert_eq!((deepest(""), deepest("low")), (Some("xhigh"), Some("xhigh")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_level_that_a_saved_local_connection_refuses_is_left_out() {
    for status in [400, 422, 500] {
        assert_eq!(levels_of_a_turn("high", Some(status)).await, [Some("high".to_string()), None], "{status}");
    }
}

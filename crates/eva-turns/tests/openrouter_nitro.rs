use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Once;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eva_harness::{
    ApprovalGate, ContextBudget, HarnessConfig, Session, StopReason, Workspace,
};
use eva_router::{Lane, LaneKind, LaneLimits, ModelPurpose};
use eva_turns::gauges::{CostKind, LiveMeter, Meter};
use eva_turns::prices::{lane_model_price, lookup_price, OPENROUTER_URL};
use eva_turns::{
    lane_price, learn_facts, model_facts, run_turn, service_effort, service_levels, takes_pictures,
    takes_video, ContextWindowStore, LaneModelOptions, ModelFacts, ToolRole, TurnRequest,
    WindowSource,
};
use serde_json::{json, Value};

const BASE_MODEL: &str = "demo/demo-v4.1-flash-1214";
const NITRO_MODEL: &str = "demo/demo-v4.1-flash-1214:nitro";
const FREE_BASE: &str = "demo/free-base";
const FREE_MODEL: &str = "demo/free-base:free";
const FREE_BASE_NITRO: &str = "demo/free-base:nitro";
const CUSTOM_URL: &str = "https://custom.example.com/v1";

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "eva-turns-nitro-{prefix}-{}-{n}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn seed_catalogs() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        learn_facts(
            OPENROUTER_URL,
            vec![
                (
                    BASE_MODEL.into(),
                    ModelFacts {
                        context: Some(131_072),
                        answer: Some(16_384),
                        tools: Some(true),
                        images: Some(true),
                        video: Some(false),
                        efforts: Some(vec!["low".into(), "high".into(), "max".into()]),
                        default_effort: "high".into(),
                        input_price: Some(0.05),
                        output_price: Some(0.24),
                        cache_read_price: Some(0.018),
                        cache_write_price: None,
                        ..Default::default()
                    },
                ),
                (
                    FREE_BASE.into(),
                    ModelFacts {
                        context: Some(65_536),
                        answer: Some(8_192),
                        tools: Some(true),
                        images: Some(false),
                        efforts: Some(vec!["low".into(), "medium".into()]),
                        input_price: Some(0.0),
                        output_price: Some(0.0),
                        ..Default::default()
                    },
                ),
                (
                    FREE_MODEL.into(),
                    ModelFacts {
                        context: Some(65_536),
                        answer: Some(8_192),
                        tools: Some(true),
                        input_price: Some(0.0),
                        output_price: Some(0.0),
                        ..Default::default()
                    },
                ),
                (
                    "openrouter/free".into(),
                    ModelFacts {
                        context: Some(128_000),
                        tools: Some(true),
                        input_price: Some(0.0),
                        output_price: Some(0.0),
                        ..Default::default()
                    },
                ),
            ],
        );
        learn_facts(
            CUSTOM_URL,
            vec![(
                BASE_MODEL.into(),
                ModelFacts {
                    context: Some(65_536),
                    tools: Some(true),
                    input_price: Some(1.0),
                    output_price: Some(4.0),
                    ..Default::default()
                },
            )],
        );
    });
}

fn lane_for(base_url: &str, service: &str, model: &str, thinking_level: &str) -> Lane {
    Lane {
        id: "or-nitro-test".into(),
        label: "OpenRouter Demo".into(),
        enabled: true,
        kind: LaneKind::OpenAi {
            base_url: base_url.into(),
            model: model.into(),
            api_key: "demo-key".into(),
            service: service.into(),
        },
        purposes: vec![ModelPurpose::Reasoning],
        limits: LaneLimits {
            thinking_level: thinking_level.into(),
            ..LaneLimits::default()
        },
        read_only: false,
    }
}

fn spawn_fake_server(responses: Vec<String>) -> (String, thread::JoinHandle<Vec<(String, Value)>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    // Relay-shaped loopback URL so OpenRouter facts do not trigger live network refreshes while
    // `service` remains canonical `https://openrouter.ai/api/v1`.
    let url = format!("http://{addr}/{}/v1", "a".repeat(43));
    let handle = thread::spawn(move || {
        let mut captured = Vec::with_capacity(responses.len());
        for reply in responses {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut got = Vec::new();
            let mut part = [0u8; 4096];
            let (head_end, length) = loop {
                let read = stream.read(&mut part).unwrap();
                assert!(read > 0, "expected full HTTP request");
                got.extend_from_slice(&part[..read]);
                let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8_lossy(&got[..end]);
                let length = head
                    .lines()
                    .skip(1)
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.trim()
                            .eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if got.len() >= end + 4 + length {
                    break (end, length);
                }
            };
            let head = String::from_utf8_lossy(&got[..head_end]).into_owned();
            let body: Value =
                serde_json::from_slice(&got[head_end + 4..head_end + 4 + length]).unwrap();
            captured.push((head, body));
            stream.write_all(reply.as_bytes()).unwrap();
        }
        captured
    });
    (url, handle)
}

#[test]
fn nitro_inherits_base_abilities_without_fixed_or_free_prices_and_keeps_membership_tests() {
    seed_catalogs();

    // Abilities match base model, while all fixed price fields are cleared for :nitro.
    let base_facts = model_facts(OPENROUTER_URL, BASE_MODEL).expect("base listed");
    let nitro_facts = model_facts(OPENROUTER_URL, NITRO_MODEL).expect("nitro inherits base");
    assert_eq!(nitro_facts.context, base_facts.context);
    assert_eq!(nitro_facts.answer, base_facts.answer);
    assert_eq!(nitro_facts.tools, Some(true));
    assert_eq!(nitro_facts.images, Some(true));
    assert_eq!(nitro_facts.video, Some(false));
    assert_eq!(nitro_facts.efforts, base_facts.efforts);
    assert_eq!(nitro_facts.default_effort, base_facts.default_effort);
    assert_eq!(nitro_facts.input_price, None);
    assert_eq!(nitro_facts.output_price, None);
    assert_eq!(nitro_facts.cache_read_price, None);
    assert_eq!(nitro_facts.cache_write_price, None);

    // Context window, effort levels, and media checks are preserved for :nitro.
    let relay = format!("http://127.0.0.1:9/{}/v1", "b".repeat(43));
    let nitro_lane = lane_for(&relay, OPENROUTER_URL, NITRO_MODEL, "high");
    let store = ContextWindowStore::in_memory();
    let ctx = LaneModelOptions::default().context_for(
        &nitro_lane,
        NITRO_MODEL,
        &ContextBudget::default(),
        &store,
    );
    assert_eq!(ctx.window.tokens, 131_072);
    assert_eq!(ctx.window.source, WindowSource::Listed);
    assert_eq!(service_levels(OPENROUTER_URL, NITRO_MODEL), ["low", "high", "max"]);
    assert_eq!(service_effort(OPENROUTER_URL, NITRO_MODEL, "medium"), "low");
    assert_eq!(takes_pictures(&nitro_lane), Some(true));
    assert!(!takes_video(&nitro_lane));

    // Never claim :nitro is free or fixed base price — even when the base model is listed as 0/0.
    for direct_or_relayed in [
        lane_for(OPENROUTER_URL, "", NITRO_MODEL, "high"),
        lane_for(&relay, OPENROUTER_URL, NITRO_MODEL, "high"),
        lane_for(OPENROUTER_URL, "", FREE_BASE_NITRO, ""),
        lane_for(OPENROUTER_URL, "", "deepseek/deepseek-v4.1-flash:nitro", ""),
    ] {
        assert_eq!(lane_model_price(&direct_or_relayed), None, "{direct_or_relayed:?}");
        assert_eq!(lane_price(&direct_or_relayed), None, "{direct_or_relayed:?}");
    }
    assert_eq!(lookup_price(Some(OPENROUTER_URL), NITRO_MODEL), None);
    assert_eq!(lookup_price(Some(OPENROUTER_URL), FREE_BASE_NITRO), None);

    // Membership tests are never bypassed: unlisted base or stacked suffixes return None.
    assert_eq!(model_facts(OPENROUTER_URL, "demo/unlisted:nitro"), None);
    assert_eq!(model_facts(OPENROUTER_URL, "demo/free-base:free:nitro"), None);
    assert_eq!(lookup_price(Some(OPENROUTER_URL), "demo/free-base:free:nitro"), None);

    // Base model and :free / openrouter/free safeguards keep their exact pricing.
    let base_price = lookup_price(Some(OPENROUTER_URL), BASE_MODEL).expect("base priced");
    assert!((base_price.input - 0.05).abs() < 1e-12);
    assert!((base_price.output - 0.24).abs() < 1e-12);
    assert!(lookup_price(Some(OPENROUTER_URL), FREE_MODEL).unwrap().is_free());
    assert!(lookup_price(Some(OPENROUTER_URL), "openrouter/free").unwrap().is_free());

    // Custom / non-canonical endpoints are completely unaffected.
    let custom_facts = model_facts(CUSTOM_URL, NITRO_MODEL).expect("custom endpoint unchanged");
    assert_eq!(custom_facts.input_price, Some(1.0));
    assert_eq!(custom_facts.output_price, Some(4.0));
    let custom_price = lookup_price(Some(CUSTOM_URL), NITRO_MODEL).expect("custom price unchanged");
    assert!((custom_price.input - 1.0).abs() < 1e-12);
    assert!((custom_price.output - 4.0).abs() < 1e-12);
}

#[test]
fn nitro_turn_on_local_fake_transport_preserves_route_tools_effort_tokens_and_reported_cost() {
    seed_catalogs();

    let dir = TempDir::new("turn");
    fs::write(dir.path.join("note.txt"), "hello from workspace\n").unwrap();

    // Step 1: tool call with reasoning + provider-reported cost ($0.0031).
    let sse_step1 = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
         : OPENROUTER PROCESSING\n\n\
         data: {}\n\n\
         data: {}\n\n\
         data: {}\n\n\
         data: [DONE]\n\n",
        json!({"choices":[{"index":0,"delta":{"role":"assistant","content":"","reasoning":"Check note.txt."}}]}),
        json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"note.txt\"}"}}]},"finish_reason":"tool_calls"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":400,"completion_tokens":20,"total_tokens":420,"cost":0.0031}}),
    );
    // Step 2: final answer with cached tokens + provider-reported cost ($0.0042).
    let sse_step2 = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
         : OPENROUTER PROCESSING\n\n\
         data: {}\n\n\
         data: {}\n\n\
         data: [DONE]\n\n",
        json!({"choices":[{"index":0,"delta":{"content":"Read note.txt."},"finish_reason":"stop"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":900,"completion_tokens":45,"total_tokens":945,"prompt_tokens_details":{"cached_tokens":300},"cost":0.0042}}),
    );

    let (relay_url, server) = spawn_fake_server(vec![sse_step1, sse_step2]);
    let nitro_lane = lane_for(&relay_url, OPENROUTER_URL, NITRO_MODEL, "high");

    let meter = LiveMeter::default();
    let mut cfg = HarnessConfig::default();
    cfg.usage_observer = Some(meter.observer());
    let mut session = Session::create(&dir.path, "nitro-turn").unwrap();
    let store = ContextWindowStore::in_memory();
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let lanes = vec![nitro_lane];
    let meter_for_events = meter.clone();
    let lanes_for_events = lanes.clone();

    let outcome = run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace: Workspace::new(&dir.path).unwrap(),
            role: ToolRole::ReadOnly,
            harness_config: cfg,
            user_input: "Read note.txt".into(),
            images: Vec::new(),
            lane_options: LaneModelOptions::default(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut session,
        &store,
        &mut gate,
        &cancel,
        &mut |ev| meter_for_events.hears(&ev, &lanes_for_events),
    )
    .expect("nitro turn succeeds");

    assert_eq!(outcome.turn.stop_reason, StopReason::Completed);
    assert_eq!(outcome.turn.answer, "Read note.txt.");
    assert_eq!(outcome.model_used, NITRO_MODEL);
    assert_eq!(outcome.window.tokens, 131_072);
    assert_eq!(outcome.window.source, WindowSource::Listed);
    assert_eq!(outcome.effort.as_ref().map(|e| e.level.as_str()), Some("high"));

    let gauges = meter.now();
    // Usage tokens preserved across both steps: (400 + 600) read, 300 reused, (20 + 45) written.
    assert_eq!(gauges.tokens.read, 1_000);
    assert_eq!(gauges.tokens.reused, 300);
    assert_eq!(gauges.tokens.written, 65);
    assert_eq!(gauges.tokens.requests, 2);
    // Provider-reported cost is used (0.0031 + 0.0042 = 0.0073), never free or fixed base price.
    let cost = gauges.cost.expect("provider-reported cost recorded");
    assert_eq!(cost.kind, CostKind::Price);
    assert!((cost.dollars - 0.0073).abs() < 1e-12, "got {}", cost.dollars);
    assert!((gauges.spend.paid.unwrap() - 0.0073).abs() < 1e-12);
    assert!(!gauges.cost_unknown);
    assert!(!gauges.spend.free);

    let captured = server.join().unwrap();
    assert_eq!(captured.len(), 2);
    for (head, body) in &captured {
        assert!(head.contains("/v1/chat/completions HTTP/1.1"), "{head}");
        assert!(head.to_ascii_lowercase().contains("authorization: bearer demo-key"), "{head}");
        assert_eq!(body["model"], NITRO_MODEL);
        assert_eq!(body["reasoning_effort"], "high");
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert!(
            body["tools"]
                .as_array()
                .is_some_and(|tools| tools.iter().any(|t| t["function"]["name"] == "read_file")),
            "tool support preserved: {body}"
        );
        assert!(body.get("provider").is_none(), "no provider cap or extra flags for :nitro");
        assert!(body.get("usage").is_none(), "no additional usage flag in request body");
    }
}

#[test]
fn nitro_without_reported_cost_is_unknown_never_free_and_custom_endpoints_ignore_usage_cost() {
    seed_catalogs();

    let dir = TempDir::new("unknown");
    let sse_no_cost = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
         : OPENROUTER PROCESSING\n\n\
         data: {}\n\n\
         data: {}\n\n\
         data: [DONE]\n\n",
        json!({"choices":[{"index":0,"delta":{"content":"Done."},"finish_reason":"stop"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":500,"completion_tokens":50,"total_tokens":550}}),
    );
    let sse_custom_with_cost = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
         data: {}\n\n\
         data: {}\n\n\
         data: [DONE]\n\n",
        json!({"choices":[{"index":0,"delta":{"content":"Custom done."},"finish_reason":"stop"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":1_000_000,"completion_tokens":0,"total_tokens":1_000_000,"cost":9.99}}),
    );

    let (relay_url, server) = spawn_fake_server(vec![sse_no_cost.clone(), sse_no_cost, sse_custom_with_cost]);
    let store = ContextWindowStore::in_memory();
    let cancel = AtomicBool::new(false);

    // 1. Paid-base :nitro without usage.cost -> tokens kept, cost unknown (never fixed base price).
    // 2. Free-base :nitro without usage.cost -> tokens kept, cost unknown (never claimed free).
    for (idx, model) in [NITRO_MODEL, FREE_BASE_NITRO].into_iter().enumerate() {
        let lane = lane_for(&relay_url, OPENROUTER_URL, model, "");
        let meter = LiveMeter::default();
        let mut cfg = HarnessConfig::default();
        cfg.usage_observer = Some(meter.observer());
        let mut session = Session::create(&dir.path, &format!("s-nitro-{idx}")).unwrap();
        let mut gate = ApprovalGate::allow_all();
        let lanes = vec![lane];
        let meter_for_events = meter.clone();
        let lanes_for_events = lanes.clone();

        let outcome = run_turn(
            TurnRequest {
                lanes: &lanes,
                purpose: ModelPurpose::Reasoning,
                workspace: Workspace::new(&dir.path).unwrap(),
                role: ToolRole::ReadOnly,
                harness_config: cfg,
                user_input: "Say done".into(),
                images: Vec::new(),
                lane_options: LaneModelOptions::default(),
                extra_tools: Vec::new(),
                extra_skills: Vec::new(),
            },
            &mut session,
            &store,
            &mut gate,
            &cancel,
            &mut |ev| meter_for_events.hears(&ev, &lanes_for_events),
        )
        .expect("turn succeeds");
        assert_eq!(outcome.turn.answer, "Done.");

        let gauges = meter.now();
        assert_eq!(gauges.tokens.read, 500, "{model}");
        assert_eq!(gauges.tokens.written, 50, "{model}");
        assert_eq!(gauges.tokens.requests, 1, "{model}");
        assert_eq!(gauges.cost, None, "{model}");
        assert!(gauges.cost_unknown, "{model}");
        assert!(gauges.spend.paid_unknown, "{model}");
        assert!(!gauges.spend.free, "must never mark {model} free");
    }

    // 3. Custom endpoint returning usage.cost = 9.99 ignores OpenRouter cost logic and keeps its
    //    own list price ($1/M * 1M = $1.00).
    let custom_lane = lane_for(&relay_url, CUSTOM_URL, NITRO_MODEL, "");
    let custom_meter = LiveMeter::default();
    let mut cfg = HarnessConfig::default();
    cfg.usage_observer = Some(custom_meter.observer());
    let mut session = Session::create(&dir.path, "s-custom").unwrap();
    let mut gate = ApprovalGate::allow_all();
    let lanes = vec![custom_lane];
    let meter_for_events = custom_meter.clone();
    let lanes_for_events = lanes.clone();
    let outcome = run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace: Workspace::new(&dir.path).unwrap(),
            role: ToolRole::ReadOnly,
            harness_config: cfg,
            user_input: "Say done".into(),
            images: Vec::new(),
            lane_options: LaneModelOptions::default(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut session,
        &store,
        &mut gate,
        &cancel,
        &mut |ev| meter_for_events.hears(&ev, &lanes_for_events),
    )
    .expect("custom turn succeeds");
    assert_eq!(outcome.turn.answer, "Custom done.");
    let custom_gauges = custom_meter.now();
    assert!((custom_gauges.cost.unwrap().dollars - 1.0).abs() < 1e-9);
    assert!(!custom_gauges.cost_unknown);

    let captured = server.join().unwrap();
    assert_eq!(captured[0].1["model"], NITRO_MODEL);
    assert_eq!(captured[1].1["model"], FREE_BASE_NITRO);
    assert_eq!(captured[2].1["model"], NITRO_MODEL);

    // Direct Meter check: :free remains CostKind::Free while :nitro prefers reported cost or unknown.
    let mut free_meter = Meter::new();
    let free_lane = lane_for(OPENROUTER_URL, "", FREE_MODEL, "");
    free_meter.lane(&free_lane, 65_536, 50_000);
    assert_eq!(free_meter.now().cost.map(|c| c.kind), Some(CostKind::Free));
    assert!(!free_meter.now().cost_unknown);
}

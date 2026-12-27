//! What the person writes about the model counts in Chat, and research shows its sources.
use super::*;
use crate::fake_model;

struct Chat {
    dir: tempfile::TempDir,
    cfg: EvaConfig,
    db: EvaDb,
}

impl Chat {
    fn new(url: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let lane = |id: &str, model: &str| {
            let mut lane = make_openai_lane_cfg(id, "", url);
            lane.api_key = String::new();
            lane.model = model.into();
            lane
        };
        let mut cfg = EvaConfig { lanes: vec![lane("desk", "demo-model-7"), lane("cloud", "sample-9")], ..EvaConfig::default() };
        cfg.web.enabled = false;
        let mut db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        crate::approvals_exec::init_schema(&db).unwrap();
        // The page sends which settings of the agent it shows. Only then a person chooses here.
        db.reviewed_agent_revision = Some(0);
        Self { dir, cfg, db }
    }

    fn say(&self, selector: &str, text: &str) -> ChatMessage {
        let chat_model = (!selector.is_empty()).then(|| selector.to_string());
        run_harness_turn_with_env_and_extras(
            &self.cfg, &self.db, &dot_with_cap("eva", "read_only"), "eva", "", "turn", "local-owner", text,
            &crate::router::no_progress, &no_delta, &AtomicBool::new(false), None, &BinEnv::default(),
            HarnessTurnExtras { chat_model, ..Default::default() },
        )
        .unwrap()
        .0
    }
}

#[test]
fn a_level_in_the_message_counts_for_this_answer_and_the_next_ones() {
    let (url, levels) = fake_model::start_with_levels(None);
    let mut chat = Chat::new(&url);
    for (before, text, sent, next, line) in [
        ("lane:desk", "with demo-model-7 xhigh: sort the notes", "xhigh", "lane:desk:xhigh", "Thinking: Extra high, as you wrote"),
        ("lane:desk:low", "Think at max. Sort the notes.", "xhigh", "lane:desk:xhigh", "Thinking: Extra high, because Demo Model 7 does not take Max"),
        ("", "use low effort", "low", "thinking:low", "Thinking: Low, as you wrote"),
    ] {
        let reply = chat.say(before, text);
        assert_eq!(levels.lock().unwrap().last().unwrap().as_deref(), Some(sent), "{text}");
        let notice = reply.notices.iter().find(|n| n.kind.starts_with("chat_model:")).unwrap();
        assert_eq!((notice.kind.as_str(), notice.text.as_str()), (format!("chat_model:{next}").as_str(), line));
        assert_eq!(notice.before.as_deref(), Some(before), "for Undo");
    }
    let count = |reply: &ChatMessage| reply.notices.iter().filter(|n| n.kind.starts_with("chat_model:") || n.kind == "model_named").count();
    for text in ["The video quality is high and the prices are low.", "Which level is better, high or low?", "use high effort"] {
        assert_eq!(count(&chat.say("lane:desk:high", text)), 0, "{text}");
    }
    // A routine, a messenger or another program: nobody looks at this page.
    chat.db.reviewed_agent_revision = None;
    assert_eq!(count(&chat.say("lane:desk", "use low effort")), 0);
}

#[test]
fn another_model_in_the_message_gets_a_button_and_no_silent_switch() {
    let chat = Chat::new(&fake_model::start(0));
    let reply = chat.say("lane:desk", "with sample-9 as main orchestrator: sort the notes");
    let notice = reply.notices.iter().find(|n| n.kind == "model_named").unwrap();
    assert_eq!(notice.text, "You named Sample 9. This chat uses Demo Model 7.");
    assert_eq!(notice.switch_to.as_ref().unwrap().model, "cloud");
    assert!(!reply.notices.iter().any(|n| n.kind.starts_with("chat_model:")));
}

#[test]
fn a_fact_check_without_a_link_is_asked_once_to_add_the_sources() {
    let search = || sse_tool_call("s", "search_web", r#"{"query":"demo book"}"#);
    for (text, replies, steps, answer) in [
        ("Fact check this claim for me: the demo book is new.",
            vec![search(), sse_text("It is new."), sse_text("It is new ([book](https://example.com/book)).")], 1, "It is new ([book](https://example.com/book))."),
        ("What is the demo book?", vec![search(), sse_text("A book.")], 0, "A book."),
    ] {
        let count = replies.len();
        let (url, requests) = spawn_scripted_openai(replies);
        let mut chat = Chat::new(&url);
        chat.cfg.web.enabled = true;
        let (service, _) = crate::work_sessions::tests::native_web::search_service();
        eva_webtools::SearchChoice::new(eva_webtools::SearchUse::Own, &service).unwrap().save(chat.dir.path()).unwrap();
        let reply = chat.say("lane:desk", text);
        assert_eq!(requests.lock().unwrap().len(), count, "{text}");
        assert_eq!(reply.content, answer);
        assert_eq!(reply.tools_used.iter().filter(|step| step.summary == "Adding the sources").count(), steps, "{text}");
        assert!(system_prompt_in_request(&requests.lock().unwrap()[0]).contains("Put the link of the page beside each claim"));
    }
}

#[test]
fn next_steps_become_buttons_and_never_show_as_text() {
    let answer = "Three files are left.\n\n<next>\nSort them by date\n</next>";
    let offer = "All done. Want me to sort them by date?";
    let (url, requests) = spawn_scripted_openai(vec![sse_text(answer), sse_text(offer), sse_text(answer)]);
    let mut chat = Chat::new(&url);
    let ask = |chat: &Chat| {
        let shown = std::sync::Mutex::new(String::new());
        let reply = run_harness_turn_with_env_and_extras(
            &chat.cfg, &chat.db, &dot_with_cap("eva", "read_only"), "eva", "", "turn", "local-owner", "What is left?",
            &crate::router::no_progress, &|text: &str| shown.lock().unwrap().push_str(text), &AtomicBool::new(false), None,
            &BinEnv::default(), HarnessTurnExtras { chat_model: Some("lane:desk".into()), ..Default::default() },
        )
        .unwrap()
        .0;
        let steps = reply.notices.iter().find(|n| n.kind == "next_steps").and_then(|n| n.data.clone());
        (reply.content, shown.into_inner().unwrap().trim_end().to_string(), steps)
    };
    let steps = |step: &str| Some(json!({ "steps": [step] }));
    assert_eq!(ask(&chat), ("Three files are left.".into(), "Three files are left.".into(), steps("Sort them by date")));
    assert_eq!(ask(&chat), (offer.into(), offer.into(), steps("Yes, sort them by date")));
    // A routine or a messenger has no buttons, so the model never hears of them.
    chat.db.reviewed_agent_revision = None;
    assert_eq!(ask(&chat).2, None);
    let requests = requests.lock().unwrap();
    let told: Vec<bool> = requests.iter().map(|r| r["messages"][0]["content"].as_str().unwrap().contains("<next>")).collect();
    assert_eq!(told, [true, true, false]);
}

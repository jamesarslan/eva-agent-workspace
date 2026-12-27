//! The numbers of a chat go out while the answer is written, and belong to the whole chat.
use super::*;
use eva_turns::gauges::{CostKind, Gauges};

/// The same reply with what the model read, what of it it had read before, and what it wrote.
pub(crate) fn counted(reply: String, (read, reused, written): (u64, u64, u64)) -> String {
    let usage = json!({"choices": [], "usage": {
        "prompt_tokens": read, "completion_tokens": written, "prompt_tokens_details": {"cached_tokens": reused}
    }});
    reply.replace("data: [DONE]", &format!("data: {usage}\n\ndata: [DONE]"))
}

#[test]
fn the_numbers_of_a_chat_come_with_every_answer_and_go_on_with_the_next_message() {
    let f = project_fixture("chat-gauges");
    crate::approvals_exec::init_schema(&f.db).unwrap();
    let (url, _) = spawn_scripted_openai(vec![
        counted(sse_tool_call("a", "read_file", r#"{"path":"README.md"}"#), (3_000, 0, 40)),
        counted(sse_text("It is a readme."), (3_100, 3_000, 60)),
        counted(sse_text("Yes."), (3_300, 3_100, 10)),
    ]);
    let cfg = make_test_cfg(&url, &f.ws, &f.dir.join("no-workbench"), &f.repo);
    let dot = dot_with_cap("eva", "read_only");
    let thread = chat_in_project(&f.db, "eva", &f.project);
    let say = |words: &str| -> (Vec<Gauges>, Option<crate::activity::Tokens>) {
        let (heard, last) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(None)));
        let (copy, end) = (Arc::clone(&heard), Arc::clone(&last));
        let recorder = crate::activity::TurnRecorder::start(&f.db, "eva", &thread, Box::new(move |snap| *end.lock().unwrap() = snap.tokens))
            .with_gauges(Box::new(move |gauges| copy.lock().unwrap().push(gauges.clone())));
        run_harness_turn_with_env_and_extras(
            &cfg, &f.db, &dot, "eva", &thread, recorder.id(), "owner", words,
            &crate::router::no_progress, &no_delta, &AtomicBool::new(false), None, &BinEnv::default(),
            HarnessTurnExtras { recorder: Some(&recorder), ..Default::default() },
        )
        .unwrap();
        recorder.finish_done("demo");
        let (heard, last) = (heard.lock().unwrap().clone(), *last.lock().unwrap());
        (heard, last)
    };

    let (first, tokens) = say("What is in the readme?");
    let end = first.last().unwrap();
    // The last request holds the whole conversation. What was read before is not counted again.
    assert_eq!(end.context.as_ref().map(|c| c.used), Some(3_160));
    assert!(end.context.as_ref().is_some_and(|c| c.room > 0 && c.room < c.window));
    assert_eq!((end.tokens.read, end.tokens.reused, end.tokens.written, end.tokens.requests), (3_100, 3_000, 100, 2));
    assert_eq!(end.cost.map(|cost| cost.kind), Some(CostKind::Free));
    assert!(first.iter().any(|g| g.tokens.requests == 1), "one after every request");
    assert_eq!(tokens.map(|t| (t.read, t.reused, t.written)), Some((3_100, 3_000, 100)));

    let (second, _) = say("Is that all?");
    let end = second.last().unwrap();
    assert_eq!((end.tokens.read, end.turn.read), (3_300, 200));
    assert_eq!(end.context.as_ref().map(|c| c.used), Some(3_310));
    let _ = std::fs::remove_dir_all(&f.dir);
}

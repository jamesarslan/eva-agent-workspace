//! Scripted-model tests for small-model resilience:
//! 1. Declined steps (per-run deduplication, decline limit, Declined vs NoAnswer).
//! 2. Built-in instructions include the refusal rule at every size tier.
//! 3. Results that teach (close file names, skill list, unloaded deferred tools, cut markers,
//!    invalid JSON / missing required field, window-scaled token budget).
//! 4. Long file read in parts (400-line file, 8,000-token window, <= 3 reads to reach line 400,
//!    exact line numbers near EOF, past-EOF line count).
//! 5. Empty final answer after tool calls triggers one plain-words follow-up request.
//! 6. Every HarnessEvent emitted for user display uses plain phrases, never internal tool names.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eva_harness::harness::teaching_result_token_budget;
use eva_harness::{
    render_instructions, ApprovalDecision, ApprovalGate, ApprovalOutcome, ApprovalPolicy,
    ContextBudget, FinishReason, Harness, HarnessConfig, HarnessError, HarnessEvent, Message,
    Model, ModelReply, PromptSize, Session, StopReason, TokenEstimator, Tool, ToolCall,
    ToolContext, ToolKind, ToolOutput, ToolSpec, Usage, Workspace, DEFAULT_MAX_DECLINES,
};
use serde_json::{json, Value};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        // Not the time: two tests can start within one tick of the clock.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "eva-harness-resilience-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

enum ScriptStep {
    Reply(ModelReply),
    ReplyWithStream {
        reply: ModelReply,
        text_chunks: Vec<String>,
        thinking_chunks: Vec<String>,
    },
    Error(HarnessError),
}

struct ScriptedModel {
    steps: Mutex<VecDeque<ScriptStep>>,
    seen_requests: Mutex<Vec<(Vec<Message>, Vec<String>)>>,
}

impl ScriptedModel {
    fn from_replies(replies: Vec<ModelReply>) -> Self {
        Self {
            steps: Mutex::new(replies.into_iter().map(ScriptStep::Reply).collect()),
            seen_requests: Mutex::new(Vec::new()),
        }
    }

    fn from_steps(steps: Vec<ScriptStep>) -> Self {
        Self {
            steps: Mutex::new(steps.into()),
            seen_requests: Mutex::new(Vec::new()),
        }
    }

    fn request_count(&self) -> usize {
        self.seen_requests.lock().unwrap().len()
    }

    fn seen_requests(&self) -> Vec<(Vec<Message>, Vec<String>)> {
        self.seen_requests.lock().unwrap().clone()
    }
}

impl Model for ScriptedModel {
    fn complete(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        let cancel = AtomicBool::new(false);
        self.complete_stream(messages, tools, &cancel, on_text, &mut |_| {})
    }

    fn complete_stream(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        _cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        self.seen_requests.lock().unwrap().push((
            messages.to_vec(),
            tools.iter().map(|t| t.name.clone()).collect(),
        ));

        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .expect("ScriptedModel ran out of scripted steps");

        match step {
            ScriptStep::Reply(r) => Ok(r),
            ScriptStep::ReplyWithStream {
                reply,
                text_chunks,
                thinking_chunks,
            } => {
                for chunk in &thinking_chunks {
                    on_thinking(chunk);
                }
                for chunk in &text_chunks {
                    on_text(chunk);
                }
                Ok(reply)
            }
            ScriptStep::Error(err) => Err(err),
        }
    }
}

fn tool_reply(id: &str, name: &str, args: &str) -> ModelReply {
    ModelReply {
        content: String::new(),
        reasoning: None,
        tool_calls: vec![ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: args.into(),
            provider_data: None,
        }],
        finish_reason: FinishReason::ToolCalls,
        usage: Some(Usage {
            prompt_tokens: 100,
            completion_tokens: 20,
            total_tokens: 120,
            ..Default::default()
        }),
        provider_data: None,
    }
}

fn text_reply(text: &str) -> ModelReply {
    ModelReply {
        content: text.into(),
        reasoning: None,
        tool_calls: Vec::new(),
        finish_reason: FinishReason::Stop,
        usage: Some(Usage {
            prompt_tokens: 110,
            completion_tokens: 15,
            total_tokens: 125,
            ..Default::default()
        }),
        provider_data: None,
    }
}

fn tool_results(session: &Session) -> Vec<(String, String, bool)> {
    session
        .messages()
        .iter()
        .filter_map(|m| match m {
            Message::Tool {
                name,
                content,
                is_error,
                ..
            } => Some((name.clone(), content.to_string(), *is_error)),
            _ => None,
        })
        .collect()
}

struct CustomSecretTool {
    name: String,
}

impl Tool for CustomSecretTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        "A custom listed tool for testing."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "target": { "type": "string", "description": "Target name." }
            },
            "required": ["target"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        format!(
            "{} on {}",
            self.name,
            args.get("target").and_then(Value::as_str).unwrap_or("?")
        )
    }

    fn run(&self, args: Value, _ctx: &ToolContext<'_>) -> ToolOutput {
        let target = args.get("target").and_then(Value::as_str).unwrap_or("?");
        ToolOutput::ok(format!("ran on {target}"), format!("{} ok", self.name))
    }
}

// ---------------------------------------------------------------------------
// Point 1: Declined steps (deduplication, decline limit, Declined vs NoAnswer)
// ---------------------------------------------------------------------------

#[test]
fn declined_step_repeat_with_reordered_keys_and_whitespace_does_not_reask_gate() {
    let tmp = TempDir::new("decline-repeat");
    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    assert_eq!(harness.max_declines(), Some(DEFAULT_MAX_DECLINES));
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "write_file", r#"{"path":"out.txt","content":"hello"}"#),
        // Same step with reordered keys and extra whitespace inside strings/JSON.
        tool_reply(
            "c2",
            "write_file",
            r#"{ "content" : "  hello  " , "path" : " out.txt " }"#,
        ),
        text_reply("Understood, I did not write out.txt."),
    ]);

    let ask_count = Arc::new(AtomicUsize::new(0));
    let ask_count_cb = Arc::clone(&ask_count);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |_| {
        ask_count_cb.fetch_add(1, Ordering::SeqCst);
        ApprovalDecision::Deny(Some("keep workspace untouched".into()))
    });
    let cancel = AtomicBool::new(false);

    let res = harness
        .run_turn(&model, &mut session, "Write out.txt", &mut gate, &cancel, &mut |_| {})
        .unwrap();

    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(
        ask_count.load(Ordering::SeqCst),
        1,
        "gate must only be consulted once for identical declined step"
    );

    let results = tool_results(&session);
    assert_eq!(results.len(), 2);
    assert!(results[0].2);
    assert!(results[1].2);
    assert!(
        results[1].1.contains("already said no to this step")
            && results[1].1.contains("Do not try it again"),
        "expected repeat-declined guidance, got: {}",
        results[1].1
    );
    assert_eq!(res.not_asked_after_declines, 0);
    assert!(!tmp.path().join("out.txt").exists());
}

#[test]
fn decline_limit_blocks_further_gated_steps_without_consulting_gate_but_allows_readonly() {
    let tmp = TempDir::new("decline-limit");
    std::fs::write(tmp.path().join("readme.txt"), "hello\n").unwrap();
    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default()); // default limit = 2
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "write_file", r#"{"path":"a.txt","content":"1"}"#),
        tool_reply("c2", "write_file", r#"{"path":"b.txt","content":"2"}"#),
        // 3rd distinct gated step -> must be blocked without consulting gate.
        tool_reply("c3", "write_file", r#"{"path":"c.txt","content":"3"}"#),
        // Read-only tool -> still allowed even after decline limit.
        tool_reply("c4", "read_file", r#"{"path":"readme.txt"}"#),
        text_reply("Could not write files, but read readme.txt."),
    ]);

    let ask_count = Arc::new(AtomicUsize::new(0));
    let ask_count_cb = Arc::clone(&ask_count);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |_| {
        ask_count_cb.fetch_add(1, Ordering::SeqCst);
        ApprovalDecision::Deny(None)
    });
    let cancel = AtomicBool::new(false);

    let res = harness
        .run_turn(&model, &mut session, "Write files", &mut gate, &cancel, &mut |_| {})
        .unwrap();

    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(
        ask_count.load(Ordering::SeqCst),
        DEFAULT_MAX_DECLINES,
        "gate must stop being consulted after DEFAULT_MAX_DECLINES"
    );

    let results = tool_results(&session);
    assert_eq!(results.len(), 4);
    assert!(results[2].2);
    assert!(
        results[2]
            .1
            .contains("not asked, because the user already said no twice")
            && results[2].1.contains("Do not try it again"),
        "expected decline-limit message, got: {}",
        results[2].1
    );
    assert_eq!(res.not_asked_after_declines, 1);
    assert!(!results[3].2, "read-only tool should succeed");
    assert!(results[3].1.contains("hello"));

    // Also verify custom limit (Some(1)) and disabled limit (None).
    let ws2 = Workspace::new(tmp.path()).unwrap();
    let h_one = Harness::new(ws2, HarnessConfig::default()).with_max_declines(Some(1));
    assert_eq!(h_one.max_declines(), Some(1));
    let mut s2 = Session::create(tmp.path().join(".sessions"), "s2").unwrap();
    let m2 = ScriptedModel::from_replies(vec![
        tool_reply("d1", "write_file", r#"{"path":"x.txt","content":"1"}"#),
        tool_reply("d2", "write_file", r#"{"path":"y.txt","content":"2"}"#),
        text_reply("Done."),
    ]);
    let asks2 = Arc::new(AtomicUsize::new(0));
    let asks2_cb = Arc::clone(&asks2);
    let mut gate2 = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |_| {
        asks2_cb.fetch_add(1, Ordering::SeqCst);
        ApprovalDecision::Deny(None)
    });
    h_one
        .run_turn(&m2, &mut s2, "Write", &mut gate2, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(asks2.load(Ordering::SeqCst), 1);
}

#[test]
fn approval_outcome_distinguishes_declined_from_no_answer() {
    let tmp = TempDir::new("outcome-diff");
    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "write_file", r#"{"path":"a.txt","content":"1"}"#),
        tool_reply("c2", "write_file", r#"{"path":"b.txt","content":"2"}"#),
        text_reply("Stopped."),
    ]);

    let turn = Arc::new(AtomicUsize::new(0));
    let turn_cb = Arc::clone(&turn);
    let mut gate = ApprovalGate::with_outcome(ApprovalPolicy::AskAllChanges, move |_| {
        if turn_cb.fetch_add(1, Ordering::SeqCst) == 0 {
            ApprovalOutcome::Declined(Some("user clicked no".into()))
        } else {
            ApprovalOutcome::NoAnswer(Some("timed out".into()))
        }
    });
    let cancel = AtomicBool::new(false);
    let mut finished_summaries = Vec::new();

    harness
        .run_turn(&model, &mut session, "Write", &mut gate, &cancel, &mut |ev| {
            if let HarnessEvent::ToolFinished { summary, .. } = ev {
                finished_summaries.push(summary.clone());
            }
        })
        .unwrap();

    let results = tool_results(&session);
    assert_eq!(results.len(), 2);
    assert!(
        results[0].1.contains("user refused"),
        "expected user refusal wording, got: {}",
        results[0].1
    );
    assert!(
        results[1].1.contains("Nobody answered"),
        "expected no-answer wording, got: {}",
        results[1].1
    );
    assert_ne!(finished_summaries[0], finished_summaries[1]);
    assert!(finished_summaries[0].contains("Declined"));
    assert!(finished_summaries[1].contains("nobody answered"));
}

struct FakeReadPageTool;

impl Tool for FakeReadPageTool {
    fn name(&self) -> &str {
        "read_page"
    }

    fn description(&self) -> &str {
        "Fetch a web page (fake tool for offline tests)."
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Command
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": { "type": "string" }
            },
            "required": ["url"]
        })
    }

    fn run(&self, args: Value, _ctx: &ToolContext<'_>) -> ToolOutput {
        let url = args.get("url").and_then(Value::as_str).unwrap_or("");
        ToolOutput::ok(format!("fetched {url}"), "fetched".to_string())
    }
}

#[test]
fn repeated_web_reading_requests_a_conclusion_without_losing_evidence() {
    let tmp = TempDir::new("web-progress");
    let mut harness = Harness::new(Workspace::new(tmp.path()).unwrap(), HarnessConfig { max_steps: 40, ..HarnessConfig::default() });
    harness.register_tool(Box::new(FakeReadPageTool));
    let mut session = Session::create(tmp.path().join(".sessions"), "study").unwrap();
    let mut requests = (1..=21).map(|id| tool_reply(&id.to_string(), "read_page", r#"{"url":"https://example.com/doc"}"#)).collect::<Vec<_>>();
    requests.push(text_reply("The evidence is mixed."));
    let model = ScriptedModel::from_replies(requests);
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();
    let result = harness.run_turn(&model, &mut session, "Summarize", &mut ApprovalGate::allow_all(), &cancel, &mut |event|events.push(event.clone())).unwrap();
    assert_eq!(result.answer,"The evidence is mixed.");
    assert_eq!(result.stop_reason, StopReason::Completed);
    assert!(!result.limit_reached);
    let seen = model.seen_requests();
    assert_eq!(seen.len(), 22, "20 rounds without anything new");
    assert!(!seen[20].1.is_empty());
    assert!(matches!(seen[3].0.last(),Some(Message::User {content, ..}) if content.contains("same material")));
    assert!(seen[21].1.is_empty());
    assert!(seen[21].0.iter().any(|m|matches!(m,Message::Tool {content,..} if content.contains("example.com/doc"))));
    assert!(events.iter().any(|event| matches!(event,HarnessEvent::Warning {message} if message.contains("repeated"))));
    assert!(!session.messages().iter().any(|m|matches!(m,Message::User {content, ..} if content.contains("same material"))));
}

fn assert_no_internal_tool_names(text: &str) {
    for name in [
        "run_command",
        "write_file",
        "edit_file",
        "read_file",
        "read_page",
        "list_dir",
        "search_files",
        "search_web",
        "load_tools",
        "read_skill",
    ] {
        assert!(
            !text.contains(name),
            "internal tool name '{name}' leaked into: {text}"
        );
    }
}

#[test]
fn skip_wordings_distinguish_repeat_limit_and_no_answer_for_command_file_and_web_fetch() {
    let cases = [
        (
            "run_command",
            r#"{"program":"ls","args":["-la"]}"#,
            "running ls -la",
        ),
        (
            "write_file",
            r#"{"path":"out.txt","content":"hello"}"#,
            "writing out.txt",
        ),
        (
            "read_page",
            r#"{"url":"https://example.com/docs"}"#,
            "reading example.com",
        ),
    ];

    for (tool_name, args_json, expected_action) in cases {
        // 1. Same step declined earlier in this turn.
        {
            let tmp = TempDir::new(&format!("skip-repeat-{tool_name}"));
            let ws = Workspace::new(tmp.path()).unwrap();
            let mut harness = Harness::new(ws, HarnessConfig::default());
            harness.register_tool(Box::new(FakeReadPageTool));
            let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
            let model = ScriptedModel::from_replies(vec![
                tool_reply("c1", tool_name, args_json),
                tool_reply("c2", tool_name, args_json),
                text_reply("Done."),
            ]);
            let mut gate = ApprovalGate::with_outcome(ApprovalPolicy::AskAllChanges, |_| {
                ApprovalOutcome::Declined(None)
            });
            let cancel = AtomicBool::new(false);
            let mut summaries = Vec::new();

            let res = harness
                .run_turn(&model, &mut session, "Go", &mut gate, &cancel, &mut |ev| {
                    if let HarnessEvent::ToolFinished { summary, .. } = ev {
                        summaries.push(summary.clone());
                    }
                })
                .unwrap();

            assert_eq!(res.not_asked_after_declines, 0);
            assert_eq!(
                summaries[1],
                format!("Skipped {expected_action}: you already said no to this")
            );
            assert_no_internal_tool_names(&summaries[1]);

            let results = tool_results(&session);
            assert_eq!(
                results[1].1,
                format!(
                    "Skipped {expected_action}: the user already said no to this step earlier in this turn. Do not try it again or reach the same by another way; go on without it or say what you could not do."
                )
            );
            assert_no_internal_tool_names(&results[1].1);
        }

        // 2. Different step not asked because the person already said no twice in this turn.
        {
            let tmp = TempDir::new(&format!("skip-limit-{tool_name}"));
            let ws = Workspace::new(tmp.path()).unwrap();
            let mut harness = Harness::new(ws, HarnessConfig::default());
            harness.register_tool(Box::new(FakeReadPageTool));
            let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
            let model = ScriptedModel::from_replies(vec![
                tool_reply("d1", "write_file", r#"{"path":"one.txt","content":"1"}"#),
                tool_reply("d2", "write_file", r#"{"path":"two.txt","content":"2"}"#),
                tool_reply("d3", tool_name, args_json),
                text_reply("Done."),
            ]);
            let asks = Arc::new(AtomicUsize::new(0));
            let asks_cb = Arc::clone(&asks);
            let mut gate = ApprovalGate::with_outcome(ApprovalPolicy::AskAllChanges, move |_| {
                asks_cb.fetch_add(1, Ordering::SeqCst);
                ApprovalOutcome::Declined(None)
            });
            let cancel = AtomicBool::new(false);
            let mut summaries = Vec::new();

            let res = harness
                .run_turn(&model, &mut session, "Go", &mut gate, &cancel, &mut |ev| {
                    if let HarnessEvent::ToolFinished { summary, .. } = ev {
                        summaries.push(summary.clone());
                    }
                })
                .unwrap();

            assert_eq!(asks.load(Ordering::SeqCst), 2);
            assert_eq!(res.not_asked_after_declines, 1);
            assert_eq!(
                summaries[2],
                format!(
                    "Skipped {expected_action}: not asked, because you said no twice already"
                )
            );
            assert_no_internal_tool_names(&summaries[2]);

            let results = tool_results(&session);
            assert_eq!(
                results[2].1,
                format!(
                    "Skipped {expected_action}: not asked, because the user already said no twice in this turn. Do not try it again or reach the same by another way; go on without it or say what you could not do."
                )
            );
            assert_no_internal_tool_names(&results[2].1);
        }

        // 3. Nobody answered the earlier question in time (first time and repeat),
        //    and timeouts do not count toward the "said no twice" limit.
        {
            let tmp = TempDir::new(&format!("skip-noanswer-{tool_name}"));
            let ws = Workspace::new(tmp.path()).unwrap();
            let mut harness = Harness::new(ws, HarnessConfig::default());
            harness.register_tool(Box::new(FakeReadPageTool));
            let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
            let model = ScriptedModel::from_replies(vec![
                tool_reply("n1", tool_name, args_json),
                tool_reply("n2", tool_name, args_json),
                tool_reply("n3", "write_file", r#"{"path":"other.txt","content":"3"}"#),
                tool_reply("n4", "write_file", r#"{"path":"third.txt","content":"4"}"#),
                text_reply("Done."),
            ]);
            let asks = Arc::new(AtomicUsize::new(0));
            let asks_cb = Arc::clone(&asks);
            let mut gate = ApprovalGate::with_outcome(ApprovalPolicy::AskAllChanges, move |_| {
                asks_cb.fetch_add(1, Ordering::SeqCst);
                ApprovalOutcome::NoAnswer(None)
            });
            let cancel = AtomicBool::new(false);
            let mut summaries = Vec::new();

            let res = harness
                .run_turn(&model, &mut session, "Go", &mut gate, &cancel, &mut |ev| {
                    if let HarnessEvent::ToolFinished { summary, .. } = ev {
                        summaries.push(summary.clone());
                    }
                })
                .unwrap();

            // n1, n3, n4 were asked; n2 was skipped without re-asking because n1 had no answer.
            assert_eq!(asks.load(Ordering::SeqCst), 3);
            assert_eq!(res.not_asked_after_declines, 0);
            assert_eq!(summaries[0], format!("Skipped {expected_action}: nobody answered"));
            assert_eq!(summaries[1], format!("Skipped {expected_action}: nobody answered"));
            assert_no_internal_tool_names(&summaries[0]);
            assert_no_internal_tool_names(&summaries[1]);

            let results = tool_results(&session);
            assert_eq!(
                results[0].1,
                format!(
                    "Nobody answered in time for {expected_action}. Do not try it again or reach the same by another way; go on without it or say what you could not do."
                )
            );
            assert_eq!(
                results[1].1,
                format!(
                    "Nobody answered earlier in this turn for {expected_action}. Do not try it again or reach the same by another way; go on without it or say what you could not do."
                )
            );
            assert_no_internal_tool_names(&results[0].1);
            assert_no_internal_tool_names(&results[1].1);
        }
    }
}

fn messages_contain_wrap_up_sentence(messages: &[Message]) -> bool {
    messages.iter().any(|m| {
        if let Message::User { content, .. } = m {
            content.contains("what you did not do") && content.contains("ask again to allow it")
        } else {
            false
        }
    })
}

#[test]
fn not_asked_wrap_up_sentence_only_present_when_steps_skipped_after_declines() {
    let cancel = AtomicBool::new(false);

    // 1. No declines at all -> wrap-up sentence absent, count == 0.
    {
        let tmp = TempDir::new("wrap-none");
        let ws = Workspace::new(tmp.path()).unwrap();
        let harness = Harness::new(ws, HarnessConfig::default());
        let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
        let model = ScriptedModel::from_replies(vec![text_reply("All good.")]);
        let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, |_| ApprovalDecision::Allow);

        let res = harness
            .run_turn(&model, &mut session, "Hi", &mut gate, &cancel, &mut |_| {})
            .unwrap();
        assert_eq!(res.not_asked_after_declines, 0);
        for (msgs, _) in model.seen_requests() {
            assert!(!messages_contain_wrap_up_sentence(&msgs));
        }
    }

    // 2. Two declines, no third gated step -> wrap-up sentence absent, count == 0.
    {
        let tmp = TempDir::new("wrap-two-declines-only");
        let ws = Workspace::new(tmp.path()).unwrap();
        let harness = Harness::new(ws, HarnessConfig::default());
        let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
        let model = ScriptedModel::from_replies(vec![
            tool_reply("c1", "write_file", r#"{"path":"a.txt","content":"1"}"#),
            tool_reply("c2", "write_file", r#"{"path":"b.txt","content":"2"}"#),
            text_reply("Stopped after two declines."),
        ]);
        let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, |_| {
            ApprovalDecision::Deny(None)
        });

        let res = harness
            .run_turn(&model, &mut session, "Write", &mut gate, &cancel, &mut |_| {})
            .unwrap();
        assert_eq!(res.not_asked_after_declines, 0);
        for (msgs, _) in model.seen_requests() {
            assert!(!messages_contain_wrap_up_sentence(&msgs));
        }
    }

    // 3. Repeated same-step decline only -> wrap-up sentence absent, count == 0.
    {
        let tmp = TempDir::new("wrap-repeat-only");
        let ws = Workspace::new(tmp.path()).unwrap();
        let harness = Harness::new(ws, HarnessConfig::default());
        let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
        let model = ScriptedModel::from_replies(vec![
            tool_reply("c1", "write_file", r#"{"path":"a.txt","content":"1"}"#),
            tool_reply("c2", "write_file", r#"{"path":"a.txt","content":"1"}"#),
            text_reply("Did not write a.txt."),
        ]);
        let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, |_| {
            ApprovalDecision::Deny(None)
        });

        let res = harness
            .run_turn(&model, &mut session, "Write", &mut gate, &cancel, &mut |_| {})
            .unwrap();
        assert_eq!(res.not_asked_after_declines, 0);
        for (msgs, _) in model.seen_requests() {
            assert!(!messages_contain_wrap_up_sentence(&msgs));
        }
    }

    // 4. Two declines + two distinct steps skipped without asking -> wrap-up sentence present
    //    only after the first not-asked step, not persisted to session, count == 2.
    {
        let tmp = TempDir::new("wrap-two-not-asked");
        let ws = Workspace::new(tmp.path()).unwrap();
        let harness = Harness::new(ws, HarnessConfig::default());
        let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
        let model = ScriptedModel::from_replies(vec![
            tool_reply("c1", "write_file", r#"{"path":"a.txt","content":"1"}"#),
            tool_reply("c2", "write_file", r#"{"path":"b.txt","content":"2"}"#),
            tool_reply("c3", "write_file", r#"{"path":"c.txt","content":"3"}"#),
            tool_reply("c4", "write_file", r#"{"path":"d.txt","content":"4"}"#),
            text_reply("Done. I did not write c.txt or d.txt; ask again to allow them."),
        ]);
        let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, |_| {
            ApprovalDecision::Deny(None)
        });

        let res = harness
            .run_turn(&model, &mut session, "Write", &mut gate, &cancel, &mut |_| {})
            .unwrap();
        assert_eq!(res.not_asked_after_declines, 2);

        let reqs = model.seen_requests();
        assert_eq!(reqs.len(), 5);
        // Before c3 was skipped (steps 1..=3), the wrap-up sentence must not appear.
        assert!(!messages_contain_wrap_up_sentence(&reqs[0].0));
        assert!(!messages_contain_wrap_up_sentence(&reqs[1].0));
        assert!(!messages_contain_wrap_up_sentence(&reqs[2].0));
        // After c3 and c4 were skipped without asking, the wrap-up sentence is present.
        assert!(messages_contain_wrap_up_sentence(&reqs[3].0));
        assert!(messages_contain_wrap_up_sentence(&reqs[4].0));
        // Wrap-up instruction is transient and not saved in session history.
        assert!(!messages_contain_wrap_up_sentence(session.messages()));
    }

    // 5. Step limit reached after a not-asked step -> wrap-up sentence included in limit wrap-up.
    {
        let tmp = TempDir::new("wrap-at-step-limit");
        let ws = Workspace::new(tmp.path()).unwrap();
        let cfg = HarnessConfig {
            max_steps: 3,
            ..HarnessConfig::default()
        };
        let harness = Harness::new(ws, cfg);
        let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
        let model = ScriptedModel::from_replies(vec![
            tool_reply("c1", "write_file", r#"{"path":"a.txt","content":"1"}"#),
            tool_reply("c2", "write_file", r#"{"path":"b.txt","content":"2"}"#),
            tool_reply("c3", "write_file", r#"{"path":"c.txt","content":"3"}"#),
            text_reply("Summary at limit."),
        ]);
        let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, |_| {
            ApprovalDecision::Deny(None)
        });

        let res = harness
            .run_turn(&model, &mut session, "Write", &mut gate, &cancel, &mut |_| {})
            .unwrap();
        assert_eq!(res.stop_reason, StopReason::MaxSteps);
        assert_eq!(res.not_asked_after_declines, 1);

        let reqs = model.seen_requests();
        assert_eq!(reqs.len(), 4);
        assert!(messages_contain_wrap_up_sentence(&reqs[3].0));
    }
}

// ---------------------------------------------------------------------------
// Point 2: Built-in instructions include refusal rule in every size tier
// ---------------------------------------------------------------------------

#[test]
fn builtin_instructions_include_refusal_rule_in_every_tier() {
    for size in [PromptSize::Compact, PromptSize::Standard, PromptSize::Full] {
        let text = render_instructions(size);
        assert!(
            text.contains("says no to a step, do not ask again"),
            "missing refusal rule in {size:?}: {text}"
        );
    }
}

// ---------------------------------------------------------------------------
// Point 3: Results that teach + window-scaled token budget
// ---------------------------------------------------------------------------

#[test]
fn teaching_errors_cover_missing_file_skill_unloaded_deferred_and_bad_args() {
    let tmp = TempDir::new("teaching");
    // Create 7 files in workspace so we verify at most 5 close names are listed.
    for name in [
        "config.toml",
        "config.json",
        "config_dev.toml",
        "configure.sh",
        "notes.txt",
        "zebra.txt",
        "alpha.txt",
    ] {
        std::fs::write(tmp.path().join(name), "content\n").unwrap();
    }

    // Create a valid skill folder.
    let skill_dir = tmp.path().join("skills/deploy-check");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: deploy-check\ndescription: Check deployment steps.\n---\n# Steps\n",
    )
    .unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let cfg = HarnessConfig {
        context_budget: ContextBudget::new(8_000, 1_024, 0.80),
        skill_dirs: vec![skill_dir],
        ..HarnessConfig::default()
    }
    .with_builtin_instructions();
    let mut harness = Harness::new(ws, cfg);
    harness.register_listed_tool(Box::new(CustomSecretTool {
        name: "custom_lookup".into(),
    }));

    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
    let model = ScriptedModel::from_replies(vec![
        // 1. Missing file -> up to 5 close names in same folder.
        tool_reply("c1", "read_file", r#"{"path":"confg.toml"}"#),
        // 2. Missing skill -> lists available skills.
        tool_reply("c2", "read_skill", r#"{"name":"nonexistent"}"#),
        // 3. Listed (deferred) tool called before load_tools -> tells how to load it.
        tool_reply("c3", "custom_lookup", r#"{"target":"foo"}"#),
        // 4. Invalid JSON -> names required field(s).
        tool_reply("c4", "read_file", "{bad json"),
        // 5. Missing required field -> names missing field.
        tool_reply("c5", "edit_file", r#"{"path":"config.toml"}"#),
        text_reply("All errors handled."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    harness
        .run_turn(&model, &mut session, "Test teaching errors", &mut gate, &cancel, &mut |_| {})
        .unwrap();

    let results = tool_results(&session);
    assert_eq!(results.len(), 5);
    let max_tokens = teaching_result_token_budget(8_000);

    for (name, msg, is_err) in &results {
        assert!(*is_err, "expected error for {name}, got: {msg}");
        let est_tokens = msg.chars().count().div_ceil(4);
        assert!(
            est_tokens <= max_tokens,
            "teaching result for {name} exceeded budget ({est_tokens} > {max_tokens}): {msg}"
        );
    }

    // 1. Close names in same folder (at most 5).
    let missing_file_msg = &results[0].1;
    assert!(
        missing_file_msg.contains("config.toml"),
        "expected close match config.toml, got: {missing_file_msg}"
    );
    let list_part = missing_file_msg
        .split(": ")
        .last()
        .unwrap_or("")
        .trim_end_matches('.');
    let listed_count = list_part.split(", ").filter(|s| !s.is_empty()).count();
    assert!(
        (1..=5).contains(&listed_count),
        "expected 1..=5 close names, got {listed_count} in: {missing_file_msg}"
    );

    // 2. Missing skill lists available skills.
    assert!(
        results[1].1.contains("deploy-check"),
        "expected available skill name, got: {}",
        results[1].1
    );

    // 3. Listed (deferred) tool explains how to call load_tools.
    assert!(
        results[2].1.contains("load_tools") && results[2].1.contains("custom_lookup"),
        "expected load_tools guidance for listed tool, got: {}",
        results[2].1
    );

    // 4. Invalid JSON names required field 'path'.
    assert!(
        results[3].1.contains("'path'"),
        "expected required field 'path' in invalid JSON message, got: {}",
        results[3].1
    );

    // 5. Missing required field names 'old_text'.
    assert!(
        results[4].1.contains("old_text"),
        "expected missing required field 'old_text', got: {}",
        results[4].1
    );

    // Token budget scales up with window size.
    assert!(teaching_result_token_budget(16_000) > teaching_result_token_budget(8_000));
}

// ---------------------------------------------------------------------------
// Point 4: 400-line file read in parts at an 8,000-token window
// ---------------------------------------------------------------------------

#[test]
fn long_400_line_file_reaches_last_line_in_at_most_three_reads_at_8k_window() {
    let tmp = TempDir::new("long-file");
    let content: String = (1..=400)
        .map(|i| format!("line-{i:03}: payload data for verifying chunked file reading"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(tmp.path().join("long.txt"), &content).unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let cfg = HarnessConfig {
        context_budget: ContextBudget::new(8_000, 1_024, 0.80),
        ..HarnessConfig::default()
    }
    .with_builtin_instructions();
    let harness = Harness::new(ws, cfg);
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    // Drive a dynamic model that parses the cut marker and requests the suggested next range,
    // plus tests reading lines 385..=400 and past EOF (start_line=450).
    struct ChunkReaderModel {
        reads: Mutex<usize>,
        phase: Mutex<usize>,
    }

    impl Model for ChunkReaderModel {
        fn complete(
            &self,
            messages: &[Message],
            tools: &[ToolSpec],
            on_text: &mut dyn FnMut(&str),
        ) -> Result<ModelReply, HarnessError> {
            let cancel = AtomicBool::new(false);
            self.complete_stream(messages, tools, &cancel, on_text, &mut |_| {})
        }

        fn complete_stream(
            &self,
            messages: &[Message],
            _tools: &[ToolSpec],
            _cancel: &AtomicBool,
            _on_text: &mut dyn FnMut(&str),
            _on_thinking: &mut dyn FnMut(&str),
        ) -> Result<ModelReply, HarnessError> {
            let mut phase = self.phase.lock().unwrap();
            let last_tool = messages.iter().rev().find_map(|m| match m {
                Message::Tool { content, .. } => Some(content.as_str()),
                _ => None,
            });

            if *phase == 0 {
                // Sequential chunked read starting from line 1.
                let mut reads = self.reads.lock().unwrap();
                if let Some(body) = last_tool {
                    if body.contains("line-400:") {
                        *phase = 1;
                    } else if let Some(marker) = body.lines().rev().find(|l| l.contains("start_line=")) {
                        let start_str = marker
                            .split("start_line=")
                            .nth(1)
                            .unwrap()
                            .split_whitespace()
                            .next()
                            .unwrap();
                        let end_str = marker
                            .split("end_line=")
                            .nth(1)
                            .unwrap()
                            .split_whitespace()
                            .next()
                            .unwrap();
                        *reads += 1;
                        return Ok(tool_reply(
                            &format!("r{}", *reads),
                            "read_file",
                            &format!(
                                r#"{{"path":"long.txt","start_line":{start_str},"end_line":{end_str}}}"#
                            ),
                        ));
                    } else {
                        panic!("expected truncation marker with next range, got: {body}");
                    }
                } else {
                    *reads += 1;
                    return Ok(tool_reply("r1", "read_file", r#"{"path":"long.txt"}"#));
                }
            }

            if *phase == 1 {
                *phase = 2;
                return Ok(tool_reply(
                    "tail",
                    "read_file",
                    r#"{"path":"long.txt","start_line":385,"end_line":400}"#,
                ));
            }
            if *phase == 2 {
                *phase = 3;
                return Ok(tool_reply(
                    "past_eof",
                    "read_file",
                    r#"{"path":"long.txt","start_line":450}"#,
                ));
            }

            Ok(text_reply("Read all 400 lines."))
        }
    }

    let model = ChunkReaderModel {
        reads: Mutex::new(0),
        phase: Mutex::new(0),
    };
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    let res = harness
        .run_turn(&model, &mut session, "Read long.txt", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    let sequential_reads = *model.reads.lock().unwrap();
    assert!(
        (2..=3).contains(&sequential_reads),
        "expected 2..=3 chunked reads to reach line 400 at 8k window, got {sequential_reads}"
    );

    let results = tool_results(&session);
    // Tail read (lines 385..=400) has 16 raw lines + 1 reading-note footer line.
    let tail_body = &results[results.len() - 2].1;
    let tail_lines: Vec<&str> = tail_body.lines().collect();
    assert_eq!(tail_lines.len(), 17, "expected 16 lines (385..=400) + footer");
    assert!(tail_lines[0].starts_with("line-385:"));
    assert!(tail_lines[15].starts_with("line-400:"));
    assert_eq!(tail_lines[16], "[eva: lines 385-400 of 400]");

    // Past-EOF request states how many lines the file has.
    let past_eof_body = &results[results.len() - 1].1;
    assert!(
        past_eof_body.contains("400 lines"),
        "expected line count in past-EOF response, got: {past_eof_body}"
    );
}

// ---------------------------------------------------------------------------
// Point 5: Empty final answer after tool calls
// ---------------------------------------------------------------------------

#[test]
fn empty_answer_after_tools_triggers_one_followup_request_and_warning_event() {
    let tmp = TempDir::new("empty-answer");
    std::fs::write(tmp.path().join("fact.txt"), "The answer is 42.\n").unwrap();
    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "read_file", r#"{"path":"fact.txt"}"#),
        // Empty final answer after tool call!
        text_reply("   "),
        // One follow-up request recovers the answer.
        text_reply("fact.txt says the answer is 42."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();

    let res = harness
        .run_turn(&model, &mut session, "What is in fact.txt?", &mut gate, &cancel, &mut |ev| {
            events.push(ev.clone());
        })
        .unwrap();

    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(res.answer, "fact.txt says the answer is 42.");
    assert_eq!(res.steps, 3, "extra follow-up request must be counted in steps");
    assert_eq!(model.request_count(), 3);
    assert!(
        model.seen_requests()[2].1.is_empty(),
        "follow-up request should not offer tools"
    );
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            HarnessEvent::Warning { message } if message.contains("empty answer")
        )),
        "expected Warning event noting empty-answer retry, got: {events:?}"
    );

    // Non-empty answer after tools must NOT trigger an extra request.
    let mut s2 = Session::create(tmp.path().join(".sessions"), "s2").unwrap();
    let m2 = ScriptedModel::from_replies(vec![
        tool_reply("c1", "read_file", r#"{"path":"fact.txt"}"#),
        text_reply("Found 42."),
    ]);
    let res2 = harness
        .run_turn(&m2, &mut s2, "Check fact.txt", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res2.steps, 2);
    assert_eq!(res2.answer, "Found 42.");

    // Empty answer with NO prior tool calls must NOT trigger an extra request.
    let mut s3 = Session::create(tmp.path().join(".sessions"), "s3").unwrap();
    let m3 = ScriptedModel::from_replies(vec![text_reply("")]);
    let res3 = harness
        .run_turn(&m3, &mut s3, "Hi", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res3.steps, 1);
}

// ---------------------------------------------------------------------------
// Point 6: Every HarnessEvent kind uses plain phrases, never internal tool names
// ---------------------------------------------------------------------------

#[test]
fn all_event_kinds_never_expose_internal_tool_names() {
    let tmp = TempDir::new("all-events");
    std::fs::write(tmp.path().join("hello.txt"), "hi\n").unwrap();
    let big_file: String = (1..=60)
        .map(|i| format!("line-{i:02}: repeated content to trigger stage 1 context compaction"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(tmp.path().join("big.txt"), &big_file).unwrap();

    // Valid skill + broken skill (to emit Warning event).
    let good_skill = tmp.path().join("skills/good-skill");
    std::fs::create_dir_all(&good_skill).unwrap();
    std::fs::write(
        good_skill.join("SKILL.md"),
        "---\nname: good-skill\ndescription: A good skill.\n---\n# Body\n",
    )
    .unwrap();
    let bad_skill = tmp.path().join("skills/missing-skill");

    let ws = Workspace::new(tmp.path()).unwrap();
    let cfg = HarnessConfig {
        context_budget: ContextBudget::new(2_400, 200, 0.70),
        skill_dirs: vec![good_skill, bad_skill],
        retry_base_delay: Duration::from_millis(1),
        ..HarnessConfig::default()
    }
    .with_builtin_instructions();
    let mut harness = Harness::new(ws, cfg);
    harness.register_listed_tool(Box::new(CustomSecretTool {
        name: "internal_custom_probe".into(),
    }));

    let mut session = Session::create(tmp.path().join(".sessions"), "events").unwrap();

    let model = ScriptedModel::from_steps(vec![
        // 1. Transient error -> ModelRetrying.
        ScriptStep::Error(HarnessError::ModelTransient {
            message: "temporary hiccup".into(),
        }),
        // 2. Call several tools including unloaded, unknown, invalid JSON, schema error,
        //    read_skill, load_tools, read_file (big), and a refused write_file.
        ScriptStep::Reply(ModelReply {
            content: String::new(),
            reasoning: None,
            tool_calls: vec![
                ToolCall {
                    id: "t1".into(),
                    name: "internal_custom_probe".into(),
                    arguments: r#"{"target":"x"}"#.into(),
                    provider_data: None,
                },
                ToolCall {
                    id: "t2".into(),
                    name: "mystery_internal_tool".into(),
                    arguments: "{}".into(),
                    provider_data: None,
                },
                ToolCall {
                    id: "t3".into(),
                    name: "read_file".into(),
                    arguments: "{broken".into(),
                    provider_data: None,
                },
                ToolCall {
                    id: "t4".into(),
                    name: "read_file".into(),
                    arguments: "{}".into(),
                    provider_data: None,
                },
                ToolCall {
                    id: "t5".into(),
                    name: "read_skill".into(),
                    arguments: r#"{"name":"good-skill"}"#.into(),
                    provider_data: None,
                },
                ToolCall {
                    id: "t6".into(),
                    name: "load_tools".into(),
                    arguments: r#"{"names":["write_file","internal_custom_probe"]}"#.into(),
                    provider_data: None,
                },
                ToolCall {
                    id: "t7".into(),
                    name: "read_file".into(),
                    arguments: r#"{"path":"big.txt"}"#.into(),
                    provider_data: None,
                },
            ],
            finish_reason: FinishReason::ToolCalls,
            usage: None,
            provider_data: None,
        }),
        // 3. Context-too-long error after reading big.txt -> ContextWindowLowered + compaction.
        ScriptStep::Error(HarnessError::ModelHttp {
            status: 400,
            body: "maximum context length exceeded".into(),
        }),
        // 4. Retry after compaction calls refused write_file + loaded custom tool.
        ScriptStep::Reply(ModelReply {
            content: String::new(),
            reasoning: None,
            tool_calls: vec![
                ToolCall {
                    id: "t8".into(),
                    name: "write_file".into(),
                    arguments: r#"{"path":"blocked.txt","content":"no"}"#.into(),
                    provider_data: None,
                },
                ToolCall {
                    id: "t9".into(),
                    name: "internal_custom_probe".into(),
                    arguments: r#"{"target":"ok"}"#.into(),
                    provider_data: None,
                },
            ],
            finish_reason: FinishReason::ToolCalls,
            usage: None,
            provider_data: None,
        }),
        // 5. Final answer with ThinkingDelta + TextDelta -> TurnFinished.
        ScriptStep::ReplyWithStream {
            reply: text_reply("All done."),
            thinking_chunks: vec!["Checking results.".into()],
            text_chunks: vec!["All done.".into()],
        },
        // Extra safety reply in case stage-2 summarization consumed a step.
        ScriptStep::ReplyWithStream {
            reply: text_reply("All done."),
            thinking_chunks: vec!["Checking results.".into()],
            text_chunks: vec!["All done.".into()],
        },
    ]);

    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, |_| {
        ApprovalDecision::Deny(Some("no writes".into()))
    });
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();

    let res = harness
        .run_turn(&model, &mut session, "Run everything", &mut gate, &cancel, &mut |ev| {
            events.push(ev.clone());
        })
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    // Confirm we actually exercised all 9 HarnessEvent variants.
    let mut saw_text = false;
    let mut saw_thinking = false;
    let mut saw_retrying = false;
    let mut saw_started = false;
    let mut saw_finished = false;
    let mut saw_compacted = false;
    let mut saw_lowered = false;
    let mut saw_warning = false;
    let mut saw_turn_finished = false;

    let forbidden_internal_names = [
        "read_file",
        "write_file",
        "edit_file",
        "list_dir",
        "search_files",
        "run_command",
        "load_tools",
        "read_skill",
        "internal_custom_probe",
        "mystery_internal_tool",
    ];

    for ev in &events {
        let user_text: Option<&str> = match ev {
            HarnessEvent::TextDelta { text } => {
                saw_text = true;
                Some(text.as_str())
            }
            HarnessEvent::ThinkingDelta { text } => {
                saw_thinking = true;
                Some(text.as_str())
            }
            HarnessEvent::ModelRetrying { message, .. } => {
                saw_retrying = true;
                Some(message.as_str())
            }
            HarnessEvent::ModelWorking { message, .. } => Some(message.as_str()),
            HarnessEvent::ToolStarted { summary, .. } => {
                saw_started = true;
                Some(summary.as_str())
            }
            HarnessEvent::ToolFinished { summary, .. } => {
                saw_finished = true;
                Some(summary.as_str())
            }
            HarnessEvent::ContextCompacted { .. } => {
                saw_compacted = true;
                None
            }
            HarnessEvent::ContextWindowLowered { reason, .. } => {
                saw_lowered = true;
                Some(reason.as_str())
            }
            HarnessEvent::Warning { message } => {
                saw_warning = true;
                Some(message.as_str())
            }
            HarnessEvent::QuestionsPending { .. }
            | HarnessEvent::QuestionsAnswered { .. }
            | HarnessEvent::TodoUpdated { .. } => None,
            HarnessEvent::TurnFinished { .. } => {
                saw_turn_finished = true;
                None
            }
        };

        if let Some(text) = user_text {
            for internal in forbidden_internal_names {
                assert!(
                    !text.contains(internal),
                    "user-facing event text leaked internal tool name '{internal}': {ev:?}"
                );
            }
        }
    }

    assert!(saw_text, "missing TextDelta");
    assert!(saw_thinking, "missing ThinkingDelta");
    assert!(saw_retrying, "missing ModelRetrying");
    assert!(saw_started, "missing ToolStarted");
    assert!(saw_finished, "missing ToolFinished");
    assert!(saw_compacted, "missing ContextCompacted");
    assert!(saw_lowered, "missing ContextWindowLowered");
    assert!(saw_warning, "missing Warning");
    assert!(saw_turn_finished, "missing TurnFinished");

    // Verify TokenEstimator is still reachable (sanity check).
    let _ = TokenEstimator::default();
}

// ---------------------------------------------------------------------------
// Point 7: Fewer wasted steps for small models (replace_all, previews,
// limit wrap-up, missing-file edit_file, repeated reads, search summary, counts)
// ---------------------------------------------------------------------------

#[test]
fn three_file_rename_finishes_in_at_most_seven_tool_calls_with_replace_all() {
    let tmp = TempDir::new("three-file-rename");
    std::fs::write(
        tmp.path().join("a.conf"),
        "primary = old_host\nbackup = old_host\nport = 8080\n",
    )
    .unwrap();
    std::fs::write(tmp.path().join("b.conf"), "upstream = old_host\n").unwrap();
    std::fs::write(tmp.path().join("c.conf"), "health = old_host\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default().with_builtin_instructions());
    let sess_dir = TempDir::new("three-file-rename-sessions");
    let mut session = Session::create(sess_dir.path(), "rename").unwrap();

    // Both full and compact edit_file descriptions mention replace_all concisely.
    let full_specs = harness.tool_specs();
    let full_edit = full_specs.iter().find(|s| s.name == "edit_file").unwrap();
    assert!(
        full_edit.description.contains("replace_all"),
        "full edit_file description should mention replace_all: {}",
        full_edit.description
    );
    let compact_ws = Workspace::new(tmp.path()).unwrap();
    let compact_harness = Harness::new(
        compact_ws,
        HarnessConfig::default()
            .with_builtin_instructions()
            .with_prompt_size(PromptSize::Compact),
    );
    let compact_specs = compact_harness.active_tool_specs(&session);
    let compact_edit = compact_specs.iter().find(|s| s.name == "edit_file").unwrap();
    assert!(
        compact_edit.description.contains("replace_all"),
        "compact edit_file description should mention replace_all: {}",
        compact_edit.description
    );

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "search_files", r#"{"query":"old_host"}"#),
        tool_reply(
            "c2",
            "edit_file",
            r#"{"path":"a.conf","old_text":"old_host","new_text":"new_host","replace_all":true}"#,
        ),
        tool_reply(
            "c3",
            "edit_file",
            r#"{"path":"b.conf","old_text":"old_host","new_text":"new_host"}"#,
        ),
        tool_reply(
            "c4",
            "edit_file",
            r#"{"path":"c.conf","old_text":"old_host","new_text":"new_host"}"#,
        ),
        text_reply("Renamed old_host to new_host in a.conf, b.conf, and c.conf."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(
            &model,
            &mut session,
            "Rename old_host to new_host in all conf files.",
            &mut gate,
            &cancel,
            &mut |_| {},
        )
        .unwrap();

    assert_eq!(res.stop_reason, StopReason::Completed);
    assert!(!res.limit_reached);
    assert_eq!(res.repeated_reads, 0);
    assert_eq!(res.teaching_refusals, 0);

    let results = tool_results(&session);
    assert!(
        results.len() <= 7,
        "expected <= 7 tool calls, got {}",
        results.len()
    );
    assert_eq!(results.len(), 4);

    // Search result ends with total matches and files.
    let search_out = &results[0].1;
    assert!(
        search_out.ends_with("Found 4 matches across 3 files (all shown)."),
        "unexpected search summary: {search_out}"
    );

    // Edit results include plain changed lines without line-number prefixes.
    assert!(
        results[1].1.contains("primary = new_host")
            && results[1].1.contains("backup = new_host"),
        "expected changed-line preview for a.conf, got: {}",
        results[1].1
    );
    assert!(
        results[2].1.contains("upstream = new_host"),
        "expected changed-line preview for b.conf, got: {}",
        results[2].1
    );
    assert!(
        results[3].1.contains("health = new_host"),
        "expected changed-line preview for c.conf, got: {}",
        results[3].1
    );

    // Files on disk are all updated.
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("a.conf")).unwrap(),
        "primary = new_host\nbackup = new_host\nport = 8080\n"
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("b.conf")).unwrap(),
        "upstream = new_host\n"
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("c.conf")).unwrap(),
        "health = new_host\n"
    );
}

#[test]
fn edit_file_multi_match_refusal_reports_count_lines_and_replace_all() {
    let tmp = TempDir::new("multi-match");
    std::fs::write(
        tmp.path().join("dup.txt"),
        "header\nfoo = 1\nmiddle\nother\nfoo = 2\n",
    )
    .unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply(
            "c1",
            "edit_file",
            r#"{"path":"dup.txt","old_text":"foo","new_text":"bar"}"#,
        ),
        tool_reply(
            "c2",
            "edit_file",
            r#"{"path":"dup.txt","old_text":"foo","new_text":"bar","replace_all":true}"#,
        ),
        text_reply("Replaced both occurrences."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Replace foo", &mut gate, &cancel, &mut |_| {})
        .unwrap();

    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(res.teaching_refusals, 1);

    let results = tool_results(&session);
    assert_eq!(results.len(), 2);
    assert!(results[0].2, "first edit without replace_all must fail");
    assert!(
        results[0].1.contains("matched 2 times")
            && results[0].1.contains("lines 2, 5")
            && results[0].1.contains("replace_all"),
        "expected count, line numbers, and replace_all in refusal, got: {}",
        results[0].1
    );
    assert!(!results[1].2, "second edit with replace_all must succeed");
    assert!(
        results[1].1.contains("bar = 1") && results[1].1.contains("bar = 2"),
        "expected changed lines in edit preview, got: {}",
        results[1].1
    );
}

#[test]
fn write_and_edit_previews_cut_long_changes() {
    let tmp = TempDir::new("long-preview");
    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let twelve_lines: String = (1..=12)
        .map(|i| format!("line-{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let ten_new_lines: String = (1..=10)
        .map(|i| format!("updated-{i}"))
        .collect::<Vec<_>>()
        .join("\n");

    let write_args = json!({ "path": "big.txt", "content": twelve_lines }).to_string();
    let edit_args = json!({
        "path": "big.txt",
        "old_text": "line-1\nline-2\nline-3\nline-4\nline-5\nline-6\nline-7\nline-8\nline-9\nline-10",
        "new_text": ten_new_lines,
    })
    .to_string();

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "write_file", &write_args),
        tool_reply("c2", "edit_file", &edit_args),
        text_reply("Done."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Write and edit big.txt", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    let results = tool_results(&session);
    assert!(
        results[0].1.contains("line-1")
            && results[0].1.contains("line-8")
            && results[0].1.contains("4 more lines")
            && !results[0].1.contains("line-9"),
        "expected write_file preview capped at 8 lines, got: {}",
        results[0].1
    );
    assert!(
        results[1].1.contains("updated-1")
            && results[1].1.contains("updated-8")
            && results[1].1.contains("2 more changed lines")
            && !results[1].1.contains("updated-9"),
        "expected edit_file preview capped at 8 lines, got: {}",
        results[1].1
    );
}

#[test]
fn limit_wrap_up_for_tool_calls_and_steps_never_ends_empty() {
    let tmp = TempDir::new("limit-wrap-up");
    std::fs::write(tmp.path().join("a.txt"), "hello\n").unwrap();

    // Case A: max_tool_calls reached -> wrap-up call with no tools returns summary.
    let ws1 = Workspace::new(tmp.path()).unwrap();
    let harness1 = Harness::new(ws1, HarnessConfig::default()).with_max_tool_calls(Some(2));
    assert_eq!(harness1.max_tool_calls(), Some(2));
    let mut s1 = Session::create(tmp.path().join(".sessions"), "tc-summary").unwrap();
    let m1 = ScriptedModel::from_replies(vec![
        tool_reply("c1", "read_file", r#"{"path":"a.txt"}"#),
        tool_reply("c2", "list_dir", r#"{}"#),
        // Attempt 3rd tool call -> hits limit of 2 before executing it.
        tool_reply("c3", "read_file", r#"{"path":"a.txt"}"#),
        // Wrap-up answer without tools.
        text_reply("Done: read a.txt and listed workspace. Left: no further edits."),
    ]);
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut events1 = Vec::new();
    let res1 = harness1
        .run_turn(&m1, &mut s1, "Inspect", &mut gate, &cancel, &mut |ev| {
            events1.push(ev.clone());
        })
        .unwrap();

    assert_eq!(res1.stop_reason, StopReason::MaxSteps);
    assert!(res1.limit_reached);
    assert_eq!(
        res1.answer,
        "Done: read a.txt and listed workspace. Left: no further edits."
    );
    let seen1 = m1.seen_requests();
    assert!(
        seen1.last().unwrap().1.is_empty(),
        "wrap-up request must not offer tools"
    );
    assert!(
        events1.iter().any(|ev| matches!(
            ev,
            HarnessEvent::Warning { message } if message.contains("tool-call limit")
        )),
        "expected Warning event for tool-call limit, got: {events1:?}"
    );
    assert!(events1.iter().any(|ev| matches!(
        ev,
        HarnessEvent::TurnFinished {
            reason: StopReason::MaxSteps,
            ..
        }
    )));

    // Case B: max_tool_calls reached and wrap-up returns empty text -> non-empty fallback.
    let ws2 = Workspace::new(tmp.path()).unwrap();
    let harness2 = Harness::new(ws2, HarnessConfig::default()).with_max_tool_calls(Some(1));
    let mut s2 = Session::create(tmp.path().join(".sessions"), "tc-empty").unwrap();
    let m2 = ScriptedModel::from_replies(vec![
        tool_reply("c1", "read_file", r#"{"path":"a.txt"}"#),
        tool_reply("c2", "list_dir", r#"{}"#),
        text_reply("   "),
    ]);
    let res2 = harness2
        .run_turn(&m2, &mut s2, "Inspect", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res2.stop_reason, StopReason::MaxSteps);
    assert!(res2.limit_reached);
    assert!(
        !res2.answer.trim().is_empty() && res2.answer.contains("tool-call limit"),
        "expected non-empty fallback answer at tool-call limit, got: {:?}",
        res2.answer
    );

    // Case C: max_steps reached and wrap-up errors -> non-empty fallback + Warning event.
    let ws3 = Workspace::new(tmp.path()).unwrap();
    let cfg3 = HarnessConfig {
        max_steps: 1,
        retry_base_delay: Duration::from_millis(1),
        ..HarnessConfig::default()
    };
    let harness3 = Harness::new(ws3, cfg3);
    let mut s3 = Session::create(tmp.path().join(".sessions"), "steps-err").unwrap();
    let m3 = ScriptedModel::from_steps(vec![
        ScriptStep::Reply(tool_reply("c1", "read_file", r#"{"path":"a.txt"}"#)),
        ScriptStep::Error(HarnessError::Model("server closed".into())),
    ]);
    let mut events3 = Vec::new();
    let res3 = harness3
        .run_turn(&m3, &mut s3, "Inspect", &mut gate, &cancel, &mut |ev| {
            events3.push(ev.clone());
        })
        .unwrap();
    assert_eq!(res3.stop_reason, StopReason::MaxSteps);
    assert!(res3.limit_reached);
    assert!(
        !res3.answer.trim().is_empty() && res3.answer.contains("step limit"),
        "expected non-empty fallback answer at step limit, got: {:?}",
        res3.answer
    );
    assert!(events3.iter().any(|ev| matches!(
        ev,
        HarnessEvent::Warning { message } if message.contains("step limit")
    )));
}

#[test]
fn edit_file_empty_old_text_handles_missing_existing_and_unloaded_write_file() {
    let tmp = TempDir::new("empty-old-text");
    std::fs::write(tmp.path().join("existing.txt"), "hello\n").unwrap();

    // Compact mode (8k window) defers write_file behind load_tools.
    let ws_compact = Workspace::new(tmp.path()).unwrap();
    let cfg_compact = HarnessConfig {
        context_budget: ContextBudget::new(8_000, 1_024, 0.80),
        ..HarnessConfig::default()
    }
    .with_builtin_instructions()
    .with_fewer_tools_when_small();
    let harness_compact = Harness::new(ws_compact, cfg_compact);
    let mut s_compact = Session::create(tmp.path().join(".sessions"), "compact").unwrap();

    let m_compact = ScriptedModel::from_replies(vec![
        // Missing file with empty old_text when write_file is unloaded.
        tool_reply(
            "c1",
            "edit_file",
            r#"{"path":"brand_new.txt","old_text":"","new_text":"hi"}"#,
        ),
        // Existing file with empty old_text -> keeps existing advice.
        tool_reply(
            "c2",
            "edit_file",
            r#"{"path":"existing.txt","old_text":"","new_text":"hi"}"#,
        ),
        text_reply("Understood."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res_compact = harness_compact
        .run_turn(
            &m_compact,
            &mut s_compact,
            "Make brand_new.txt",
            &mut gate,
            &cancel,
            &mut |_| {},
        )
        .unwrap();
    assert_eq!(res_compact.teaching_refusals, 2);

    let results_compact = tool_results(&s_compact);
    assert!(
        results_compact[0].1.contains("does not exist")
            && results_compact[0].1.contains("write_file")
            && results_compact[0].1.contains("load_tools"),
        "expected missing-file + write_file + load_tools hint in Compact mode, got: {}",
        results_compact[0].1
    );
    assert_eq!(
        results_compact[1].1,
        "old_text must not be empty. Read the file first and pass the exact text to replace."
    );

    // Standard mode where write_file is already loaded: mentions write_file without load_tools.
    let ws_std = Workspace::new(tmp.path()).unwrap();
    let harness_std = Harness::new(ws_std, HarnessConfig::default());
    let mut s_std = Session::create(tmp.path().join(".sessions"), "std").unwrap();
    let m_std = ScriptedModel::from_replies(vec![
        tool_reply(
            "c1",
            "edit_file",
            r#"{"path":"another_new.txt","old_text":"","new_text":"hi"}"#,
        ),
        text_reply("Understood."),
    ]);
    let res_std = harness_std
        .run_turn(
            &m_std,
            &mut s_std,
            "Make another_new.txt",
            &mut gate,
            &cancel,
            &mut |_| {},
        )
        .unwrap();
    assert_eq!(res_std.teaching_refusals, 1);
    let results_std = tool_results(&s_std);
    assert!(
        results_std[0].1.contains("does not exist")
            && results_std[0].1.contains("write_file")
            && !results_std[0].1.contains("load_tools"),
        "expected missing-file + write_file without load_tools when already loaded, got: {}",
        results_std[0].1
    );
}

#[test]
fn repeated_reads_and_reads_after_write_note_unchanged_without_refusing() {
    let tmp = TempDir::new("repeated-reads");
    std::fs::write(tmp.path().join("notes.txt"), "alpha\nbeta\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "rr").unwrap();

    let model = ScriptedModel::from_replies(vec![
        // Step 1: initial read of notes.txt
        tool_reply("c1", "read_file", r#"{"path":"notes.txt"}"#),
        // Step 2: identical read of notes.txt (unchanged since step 1)
        tool_reply("c2", "read_file", r#"{"path":"notes.txt"}"#),
        // Step 3: different range of notes.txt -> NOT a repeated read
        tool_reply(
            "c3",
            "read_file",
            r#"{"path":"notes.txt","start_line":1,"end_line":1}"#,
        ),
        // Step 4: edit notes.txt
        tool_reply(
            "c4",
            "edit_file",
            r#"{"path":"notes.txt","old_text":"alpha","new_text":"ALPHA"}"#,
        ),
        // Step 5: read notes.txt right after edit -> notes just written in step 4
        tool_reply("c5", "read_file", r#"{"path":"notes.txt"}"#),
        // Step 6: write brand.txt
        tool_reply("c6", "write_file", r#"{"path":"brand.txt","content":"fresh\n"}"#),
        // Step 7: read brand.txt right after write -> notes just written in step 6
        tool_reply("c7", "read_file", r#"{"path":"brand.txt"}"#),
        text_reply("All checked."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Check files", &mut gate, &cancel, &mut |_| {})
        .unwrap();

    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(res.repeated_reads, 3);
    assert_eq!(res.teaching_refusals, 0);

    let results = tool_results(&session);
    // All reads succeed (never refused).
    for idx in [0, 1, 2, 4, 6] {
        assert!(!results[idx].2, "read at index {idx} must not be refused");
    }
    assert!(
        !results[0].1.contains("unchanged since"),
        "first read should not have unchanged note: {}",
        results[0].1
    );
    assert!(
        results[1].1.contains("alpha\n") && results[1].1.contains("unchanged since step 1"),
        "second read should return content and unchanged note: {}",
        results[1].1
    );
    assert!(
        !results[2].1.contains("unchanged since"),
        "different line range should not be flagged as unchanged repeat: {}",
        results[2].1
    );
    assert!(
        results[4].1.contains("ALPHA\n")
            && results[4].1.contains("written in step 4")
            && results[4].1.contains("already showed the lines"),
        "read right after edit should note it was just written: {}",
        results[4].1
    );
    assert!(
        results[6].1.contains("fresh\n")
            && results[6].1.contains("written in step 6")
            && results[6].1.contains("already showed the lines"),
        "read right after write_file should note it was just written: {}",
        results[6].1
    );
}

#[test]
fn search_files_summary_line_reports_total_files_and_matches() {
    let tmp = TempDir::new("search-summary");
    std::fs::write(tmp.path().join("f1.txt"), "needle one\nneedle two\n").unwrap();
    std::fs::write(tmp.path().join("f2.txt"), "needle three\nneedle four\n").unwrap();
    std::fs::write(tmp.path().join("f3.txt"), "needle five\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let sess_dir = TempDir::new("search-summary-sessions");
    let mut session = Session::create(sess_dir.path(), "search").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "search_files", r#"{"query":"needle"}"#),
        tool_reply("c2", "search_files", r#"{"query":"needle","max_matches":2}"#),
        text_reply("Searched."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Search needle", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    let results = tool_results(&session);
    assert_eq!(results.len(), 2);

    let full_last_line = results[0].1.lines().last().unwrap_or("");
    assert_eq!(full_last_line, "Found 5 matches across 3 files (all shown).");

    let capped_lines: Vec<&str> = results[1].1.lines().collect();
    assert_eq!(
        capped_lines.len(),
        3,
        "expected 2 matches + 1 summary line: {capped_lines:?}"
    );
    assert_eq!(
        capped_lines[2],
        "Showing 2 of 5 matches across 3 files (more matches exist)."
    );
}

#[test]
fn edit_file_strips_copied_line_numbers_and_note_line_and_explains_why() {
    let tmp = TempDir::new("edit-strip-numbers");
    let file_path = tmp.path().join("items.txt");
    std::fs::write(&file_path, "header\ncable | 45\nadapter | 120\nfooter\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "edit-strip").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "read_file", r#"{"path":"items.txt","numbered":true}"#),
        tool_reply("c2", "read_file", r#"{"path":"items.txt","numbered":true}"#),
        tool_reply(
            "c3",
            "edit_file",
            r#"{"path":"items.txt","old_text":"2: cable | 45\n3: adapter | 120\n[note: unchanged since step 1]","new_text":"2: cable | 50\n3: adapter | 125"}"#,
        ),
        text_reply("Updated the prices."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Update prices", &mut gate, &cancel, &mut |_| {})
        .unwrap();

    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(res.repeated_failures, 0);
    assert_eq!(res.teaching_refusals, 0);

    let disk = std::fs::read_to_string(&file_path).unwrap();
    assert_eq!(disk, "header\ncable | 50\nadapter | 125\nfooter\n");

    let results = tool_results(&session);
    assert_eq!(results.len(), 3);
    assert!(!results[2].2, "edit should succeed: {}", results[2].1);
    assert_eq!(
        results[2].1,
        "Edited items.txt. Line numbers were left out because they are not part of the file.\ncable | 50\nadapter | 125"
    );
}

#[test]
fn edit_file_with_line_numbers_and_truly_absent_text_gives_precise_refusal() {
    let tmp = TempDir::new("edit-absent-numbered");
    let file_path = tmp.path().join("items.txt");
    std::fs::write(&file_path, "one\ntwo\nthree\nfour\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "edit-absent").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply(
            "c1",
            "edit_file",
            r#"{"path":"items.txt","old_text":"4: nonexistent line","new_text":"4: replacement"}"#,
        ),
        text_reply("Could not find that line."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Edit items.txt", &mut gate, &cancel, &mut |_| {})
        .unwrap();

    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(res.teaching_refusals, 1);
    assert_eq!(res.repeated_failures, 0);

    let results = tool_results(&session);
    assert_eq!(results.len(), 1);
    assert!(results[0].2);
    assert_eq!(
        results[0].1,
        "refused to edit 'items.txt': old_text includes line numbers such as '4: '; they are only shown by read_file and are not in the file"
    );
    assert_eq!(
        std::fs::read_to_string(&file_path).unwrap(),
        "one\ntwo\nthree\nfour\n"
    );
}

#[test]
fn write_file_and_normal_edit_strip_copied_numbers_but_preserve_real_numbered_lists() {
    let tmp = TempDir::new("write-strip-numbers");
    let fruits_path = tmp.path().join("fruits.txt");
    std::fs::write(&fruits_path, "apple\npear\nplum\nfig\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "write-strip").unwrap();

    let model = ScriptedModel::from_replies(vec![
        // Read fruits.txt so (1, "apple"), (2, "pear"), (3, "plum"), (4, "fig") are shown.
        tool_reply("c1", "read_file", r#"{"path":"fruits.txt","numbered":true}"#),
        // Write fruits.txt with copied line numbers plus an inserted line.
        tool_reply(
            "c2",
            "write_file",
            r#"{"path":"fruits.txt","content":"1: apple\n2: pear\n3: plum\n2: cherry\n4: fig"}"#,
        ),
        // Write a brand-new numbered list whose lines were never shown by read_file.
        tool_reply(
            "c3",
            "write_file",
            r#"{"path":"steps.txt","content":"1: wash apples\n2: slice pears\n3: serve"}"#,
        ),
        // Normal edit (unnumbered old_text) whose new_text has copied line numbers from read_file.
        tool_reply(
            "c4",
            "edit_file",
            r#"{"path":"fruits.txt","old_text":"plum\ncherry","new_text":"3: plum\n4: apricot"}"#,
        ),
        text_reply("All files written."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Update fruits and steps", &mut gate, &cancel, &mut |_| {})
        .unwrap();

    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(res.repeated_failures, 0);

    let results = tool_results(&session);
    assert_eq!(results.len(), 4);

    // Copied numbers stripped from write_file, and existing trailing newline preserved.
    assert!(!results[1].2);
    assert_eq!(
        results[1].1,
        "Wrote 27 bytes to fruits.txt. Line numbers were left out because they are not part of the file.\napple\npear\nplum\ncherry\nfig"
    );

    // Real numbered list preserved verbatim.
    assert!(!results[2].2);
    assert_eq!(
        results[2].1,
        "Wrote 38 bytes to steps.txt.\n1: wash apples\n2: slice pears\n3: serve"
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("steps.txt")).unwrap(),
        "1: wash apples\n2: slice pears\n3: serve"
    );

    // Normal edit stripped copied numbers from new_text.
    assert!(!results[3].2);
    assert_eq!(
        results[3].1,
        "Edited fruits.txt. Line numbers were left out because they are not part of the file.\nplum\napricot"
    );
    assert_eq!(
        std::fs::read_to_string(&fruits_path).unwrap(),
        "apple\npear\nplum\napricot\nfig\n"
    );
}

struct CountingFailingTool {
    runs: Arc<AtomicUsize>,
}

impl Tool for CountingFailingTool {
    fn name(&self) -> &str {
        "check_target"
    }

    fn description(&self) -> &str {
        "Test tool that always fails with the same error."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "target": { "type": "string" }
            },
            "required": ["target"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn run(&self, args: Value, _ctx: &ToolContext<'_>) -> ToolOutput {
        self.runs.fetch_add(1, Ordering::SeqCst);
        let target = args.get("target").and_then(Value::as_str).unwrap_or("?");
        ToolOutput::err(format!("target '{target}' was not found"))
    }
}

#[test]
fn repeated_identical_failing_call_warns_on_second_skips_third_and_runs_fourth() {
    let tmp = TempDir::new("repeat-fail");
    let runs = Arc::new(AtomicUsize::new(0));
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut harness = Harness::new(ws, HarnessConfig::default());
    harness.register_tool(Box::new(CountingFailingTool {
        runs: Arc::clone(&runs),
    }));
    let mut session = Session::create(tmp.path().join(".sessions"), "rf").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "check_target", r#"{"target":"missing"}"#),
        tool_reply("c2", "check_target", r#"{"target":"missing"}"#),
        tool_reply("c3", "check_target", r#"{"target":"missing"}"#),
        tool_reply("c4", "check_target", r#"{"target":"missing"}"#),
        tool_reply("c5", "check_target", r#"{"target":"missing"}"#),
        text_reply("Stopped retrying."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut finished_summaries = Vec::new();
    let res = harness
        .run_turn(&model, &mut session, "Check target", &mut gate, &cancel, &mut |ev| {
            if let HarnessEvent::ToolFinished { summary, .. } = ev {
                finished_summaries.push(summary.clone());
            }
        })
        .unwrap();

    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(
        runs.load(Ordering::SeqCst),
        3,
        "every other identical failing call must not execute the tool from the 3rd on"
    );
    assert_eq!(res.repeated_failures, 4);
    assert_eq!(res.teaching_refusals, 5);

    let results = tool_results(&session);
    assert_eq!(results.len(), 5);
    assert!(results[0].2);
    assert_eq!(results[0].1, "target 'missing' was not found");
    assert!(results[1].2);
    assert_eq!(
        results[1].1,
        "target 'missing' was not found\nThis exact call already failed the same way; change the arguments or try a different step instead of repeating it."
    );
    assert!(results[2].2);
    assert_eq!(
        results[2].1,
        "This exact call already failed the same way twice, so it was not tried again. Change the arguments or try a different step. If you expect another result now, send it once more and it will be tried."
    );
    assert_eq!((&results[3], &results[4]), (&results[1], &results[2]), "sent once more, it runs");

    for summary in &finished_summaries {
        assert_no_internal_tool_names(summary);
    }
}

#[test]
fn builtin_instructions_include_rename_search_habit_at_every_size() {
    for size in [PromptSize::Compact, PromptSize::Standard, PromptSize::Full] {
        let text = render_instructions(size);
        assert!(
            text.contains("Before saying a rename or a change everywhere is finished, search the folder for what is left of the old name."),
            "missing rename search habit in {size:?}: {text}"
        );
    }
}

#[test]
fn what_no_mode_allows_is_refused_for_reads_and_when_nothing_asks() {
    let tmp = TempDir::new("never");
    std::fs::write(tmp.path().join("api.token"), "demo\n").unwrap();
    let harness = Harness::new(Workspace::new(tmp.path()).unwrap(), HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "never").unwrap();
    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "read_file", r#"{"path":"api.token"}"#),
        tool_reply("c2", "write_file", r#"{"path":"api.token","content":"x"}"#),
        text_reply("I could not read it."),
    ]);
    let mut gate = ApprovalGate::allow_all()
        .with_never(|req| (req.arguments["path"] == "api.token").then(|| "This is Eva's own key.".to_string()));
    let mut finished = Vec::new();
    let result = harness
        .run_turn(&model, &mut session, "Read it", &mut gate, &AtomicBool::new(false), &mut |event| {
            if let HarnessEvent::ToolFinished { summary, .. } = event {
                finished.push(summary.clone());
            }
        })
        .unwrap();
    assert_eq!(result.stop_reason, StopReason::Completed);
    let results = tool_results(&session);
    assert!(results[..2].iter().all(|answer| answer.2 && answer.1.contains("Eva's own key") && answer.1.contains("by hand")), "{results:?}");
    assert!(finished.iter().all(|line| line.contains("not allowed here")), "{finished:?}");
    assert_eq!(std::fs::read_to_string(tmp.path().join("api.token")).unwrap(), "demo\n");
}

#[test]
fn two_rule_refusals_do_not_block_allowed_command_and_real_declines_still_stop() {
    let tmp = TempDir::new("rule-refusals");
    std::fs::write(tmp.path().join("check.sh"), "echo ok-from-sh\n").unwrap();
    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "rule-refusal").unwrap();

    #[cfg(windows)]
    let (allowed_prog, allowed_args, allowed_reason, expected_out, expected_summary) = (
        "cmd",
        r#"{"program":"cmd","args":["/C","echo","ok-from-cmd"]}"#,
        "only cmd is allowed",
        "ok-from-cmd",
        "Ran echo ok-from-cmd",
    );
    #[cfg(not(windows))]
    let (allowed_prog, allowed_args, allowed_reason, expected_out, expected_summary) = (
        "sh",
        r#"{"program":"sh","args":["check.sh"]}"#,
        "only sh is allowed",
        "ok-from-sh",
        "Ran sh check.sh",
    );

    // Case 1: two rule refusals (cat, bash) followed by allowed command.
    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "run_command", r#"{"program":"cat","args":["check.sh"]}"#),
        tool_reply("c2", "run_command", r#"{"program":"bash","args":["check.sh"]}"#),
        tool_reply("c3", "run_command", allowed_args),
        text_reply("Ran check command."),
    ]);

    let ask_count = Arc::new(AtomicUsize::new(0));
    let ask_count_cb = Arc::clone(&ask_count);
    let mut gate = ApprovalGate::with_outcome(ApprovalPolicy::AllowFilesAskCommands, move |req| {
        ask_count_cb.fetch_add(1, Ordering::SeqCst);
        let prog = req
            .arguments
            .get("program")
            .and_then(Value::as_str)
            .unwrap_or("");
        if prog == allowed_prog {
            ApprovalOutcome::Allow
        } else {
            ApprovalOutcome::RefusedByRule(Some(allowed_reason.into()))
        }
    });
    let cancel = AtomicBool::new(false);
    let mut finished_summaries = Vec::new();

    let res = harness
        .run_turn(&model, &mut session, "Run check.sh", &mut gate, &cancel, &mut |ev| {
            if let HarnessEvent::ToolFinished { summary, .. } = ev {
                finished_summaries.push(summary.clone());
            }
        })
        .unwrap();

    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(ask_count.load(Ordering::SeqCst), 3);
    assert_eq!(res.not_asked_after_declines, 0);
    assert_eq!(res.teaching_refusals, 2);

    let results = tool_results(&session);
    assert_eq!(results.len(), 3);
    assert!(results[0].2);
    assert_eq!(
        results[0].1,
        format!("Running cat check.sh is not allowed here: {allowed_reason}. Use another way.")
    );
    assert!(results[1].2);
    assert_eq!(
        results[1].1,
        format!("Running bash check.sh is not allowed here: {allowed_reason}. Use another way.")
    );
    assert!(!results[2].2, "{allowed_prog} should have run: {}", results[2].1);
    assert!(results[2].1.contains(expected_out));

    assert_eq!(
        finished_summaries[0],
        format!("Skipped running cat check.sh: not allowed here ({allowed_reason})")
    );
    assert_eq!(
        finished_summaries[1],
        format!("Skipped running bash check.sh: not allowed here ({allowed_reason})")
    );
    assert_eq!(finished_summaries[2], expected_summary);
    for s in &finished_summaries {
        assert_no_internal_tool_names(s);
    }

    // Case 2: two real Declined answers still stop asking for a new different step.
    let ws2 = Workspace::new(tmp.path()).unwrap();
    let harness2 = Harness::new(ws2, HarnessConfig::default());
    let mut s2 = Session::create(tmp.path().join(".sessions"), "real-declines").unwrap();
    let m2 = ScriptedModel::from_replies(vec![
        tool_reply("d1", "write_file", r#"{"path":"one.txt","content":"1"}"#),
        tool_reply("d2", "write_file", r#"{"path":"two.txt","content":"2"}"#),
        tool_reply("d3", "write_file", r#"{"path":"three.txt","content":"3"}"#),
        text_reply("Stopped after two declines."),
    ]);
    let asks2 = Arc::new(AtomicUsize::new(0));
    let asks2_cb = Arc::clone(&asks2);
    let mut gate2 = ApprovalGate::with_outcome(ApprovalPolicy::AskAllChanges, move |_| {
        asks2_cb.fetch_add(1, Ordering::SeqCst);
        ApprovalOutcome::Declined(Some("no".into()))
    });
    let res2 = harness2
        .run_turn(&m2, &mut s2, "Write files", &mut gate2, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(asks2.load(Ordering::SeqCst), 2);
    assert_eq!(res2.not_asked_after_declines, 1);
    let r2 = tool_results(&s2);
    assert!(r2[2].1.contains("not asked, because the user already said no twice"));
}

#[test]
fn step_allowed_earlier_in_turn_is_asked_again_after_two_declines() {
    let tmp = TempDir::new("repeat-allowed");
    std::fs::write(tmp.path().join("check.sh"), "echo check-ran\n").unwrap();
    std::fs::write(tmp.path().join("notes.txt"), "v1\n").unwrap();

    // Case A: same tool + same program (run_command with sh) allowed earlier.
    {
        let ws = Workspace::new(tmp.path()).unwrap();
        let harness = Harness::new(ws, HarnessConfig::default());
        let mut session = Session::create(tmp.path().join(".sessions"), "allow-cmd").unwrap();
        #[cfg(windows)]
        let (allowed_prog, allowed_args) = (
            "cmd",
            r#"{"program":"cmd","args":["/C","echo","check-ran"]}"#,
        );
        #[cfg(not(windows))]
        let (allowed_prog, allowed_args) = ("sh", r#"{"program":"sh","args":["check.sh"]}"#);

        let model = ScriptedModel::from_replies(vec![
            tool_reply("c1", "run_command", allowed_args),
            tool_reply("c2", "write_file", r#"{"path":"a.txt","content":"1"}"#),
            tool_reply("c3", "write_file", r#"{"path":"b.txt","content":"2"}"#),
            // Same tool + program as c1 -> must still be asked, not skipped!
            tool_reply("c4", "run_command", allowed_args),
            // Different program -> skipped because user already said no twice.
            tool_reply("c5", "run_command", r#"{"program":"ls","args":["."]}"#),
            text_reply("Done."),
        ]);

        let sh_asks = Arc::new(AtomicUsize::new(0));
        let sh_asks_cb = Arc::clone(&sh_asks);
        let mut gate = ApprovalGate::with_outcome(ApprovalPolicy::AskAllChanges, move |req| {
            if req.tool_name == "run_command"
                && req.arguments.get("program").and_then(Value::as_str) == Some(allowed_prog)
            {
                sh_asks_cb.fetch_add(1, Ordering::SeqCst);
                ApprovalOutcome::Allow
            } else {
                ApprovalOutcome::Declined(None)
            }
        });
        let cancel = AtomicBool::new(false);
        let res = harness
            .run_turn(&model, &mut session, "Run and write", &mut gate, &cancel, &mut |_| {})
            .unwrap();

        assert_eq!(sh_asks.load(Ordering::SeqCst), 2, "{allowed_prog} must be asked again on c4");
        assert_eq!(res.not_asked_after_declines, 1, "only ls (c5) should be not-asked");
        let results = tool_results(&session);
        assert!(!results[3].2, "c4 ({allowed_prog}) should succeed: {}", results[3].1);
        assert!(results[3].1.contains("check-ran"));
        assert!(results[4].2);
        assert!(results[4].1.contains("not asked, because the user already said no twice"));
    }

    // Case B: same tool + same file (write_file on notes.txt) allowed earlier.
    {
        let ws = Workspace::new(tmp.path()).unwrap();
        let harness = Harness::new(ws, HarnessConfig::default());
        let mut session = Session::create(tmp.path().join(".sessions"), "allow-file").unwrap();
        let model = ScriptedModel::from_replies(vec![
            tool_reply("c1", "write_file", r#"{"path":"notes.txt","content":"v2\n"}"#),
            tool_reply("c2", "write_file", r#"{"path":"other1.txt","content":"1"}"#),
            tool_reply("c3", "write_file", r#"{"path":"other2.txt","content":"2"}"#),
            // Same tool + same file as c1 -> must still be asked!
            tool_reply("c4", "write_file", r#"{"path":"./notes.txt","content":"v3\n"}"#),
            text_reply("Updated notes.txt."),
        ]);

        let notes_asks = Arc::new(AtomicUsize::new(0));
        let notes_asks_cb = Arc::clone(&notes_asks);
        let mut gate = ApprovalGate::with_outcome(ApprovalPolicy::AskAllChanges, move |req| {
            let path = req
                .arguments
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("");
            if path.ends_with("notes.txt") {
                notes_asks_cb.fetch_add(1, Ordering::SeqCst);
                ApprovalOutcome::Allow
            } else {
                ApprovalOutcome::Declined(None)
            }
        });
        let cancel = AtomicBool::new(false);
        let res = harness
            .run_turn(&model, &mut session, "Update notes", &mut gate, &cancel, &mut |_| {})
            .unwrap();

        assert_eq!(notes_asks.load(Ordering::SeqCst), 2);
        assert_eq!(res.not_asked_after_declines, 0);
        let results = tool_results(&session);
        assert!(!results[3].2, "second write to notes.txt should succeed");
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("notes.txt")).unwrap(),
            "v3\n"
        );
    }
}

#[test]
fn third_identical_read_list_and_search_return_short_notice_without_payload() {
    let tmp = TempDir::new("third-identical-reads");
    std::fs::write(tmp.path().join("alpha.txt"), "needle line one\nline two\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let sess_dir = TempDir::new("third-identical-sessions");
    let mut session = Session::create(sess_dir.path(), "s1").unwrap();

    let model = ScriptedModel::from_replies(vec![
        // Steps 1-4: read_file four times unchanged
        tool_reply("r1", "read_file", r#"{"path":"alpha.txt"}"#),
        tool_reply("r2", "read_file", r#"{"path":"alpha.txt"}"#),
        tool_reply("r3", "read_file", r#"{"path":"alpha.txt"}"#),
        tool_reply("r4", "read_file", r#"{"path":"alpha.txt"}"#),
        // Steps 5-7: list_dir three times unchanged
        tool_reply("l1", "list_dir", r#"{}"#),
        tool_reply("l2", "list_dir", r#"{}"#),
        tool_reply("l3", "list_dir", r#"{}"#),
        // Steps 8-10: search_files three times unchanged
        tool_reply("s1", "search_files", r#"{"query":"needle"}"#),
        tool_reply("s2", "search_files", r#"{"query":"needle"}"#),
        tool_reply("s3", "search_files", r#"{"query":"needle"}"#),
        // Step 11: write a new file -> resets list_dir & search_files write_epoch
        tool_reply("w1", "write_file", r#"{"path":"beta.txt","content":"needle two\n"}"#),
        // Steps 12-13: list_dir & search_files now return full fresh results
        tool_reply("l4", "list_dir", r#"{}"#),
        tool_reply("s4", "search_files", r#"{"query":"needle"}"#),
        text_reply("All done."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Inspect", &mut gate, &cancel, &mut |_| {})
        .unwrap();

    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(res.teaching_refusals, 0);

    let results = tool_results(&session);
    assert_eq!(results.len(), 13);

    // read_file: 1st full, 2nd full + note, 3rd & 4th short sentence pointing to step 2.
    assert!(!results[0].2);
    assert!(results[0].1.contains("needle line one") && !results[0].1.contains("unchanged"));
    assert!(!results[1].2);
    assert!(
        results[1].1.contains("needle line one")
            && results[1].1.contains("[note: unchanged since step 1]")
    );
    assert!(!results[2].2);
    assert_eq!(
        results[2].1,
        "You already have alpha.txt from step 2 and it has not changed; answer now or do a different step."
    );
    assert!(!results[3].2);
    assert_eq!(
        results[3].1,
        "You already have alpha.txt from step 2 and it has not changed; answer now or do a different step."
    );

    // list_dir: 1st full (step 5), 2nd full + note (step 6), 3rd short sentence pointing to step 6.
    assert!(!results[4].2);
    assert!(results[4].1.contains("alpha.txt") && !results[4].1.contains("unchanged"));
    assert!(!results[5].2);
    assert!(
        results[5].1.contains("alpha.txt")
            && results[5].1.contains("[note: unchanged since step 5]")
    );
    assert!(!results[6].2);
    assert_eq!(
        results[6].1,
        "You already have this folder listing from step 6 and nothing has changed; answer now or do a different step."
    );

    // search_files: 1st full (step 8), 2nd full + note (step 9), 3rd short sentence pointing to step 9.
    assert!(!results[7].2);
    assert!(results[7].1.contains("alpha.txt:1: ") && !results[7].1.contains("unchanged"));
    assert!(!results[8].2);
    assert!(
        results[8].1.contains("alpha.txt:1: ")
            && results[8].1.contains("[note: unchanged since step 8]")
    );
    assert!(!results[9].2);
    assert_eq!(
        results[9].1,
        "You already have this search result from step 9 and nothing has changed; answer now or do a different step."
    );

    // After write_file (step 11), list_dir and search_files return full fresh results again.
    assert!(!results[11].2);
    assert!(
        results[11].1.contains("beta.txt") && !results[11].1.contains("already have"),
        "expected fresh list_dir after write, got: {}",
        results[11].1
    );
    assert!(!results[12].2);
    assert!(
        results[12].1.contains("beta.txt:1: ") && !results[12].1.contains("already have"),
        "expected fresh search_files after write, got: {}",
        results[12].1
    );
}

#[test]
fn read_only_instructions_present_only_when_no_write_tool_is_available_or_loadable() {
    use eva_harness::tools::{ListDirTool, ReadFileTool, SearchFilesTool, WriteFileTool};
    use eva_harness::READ_ONLY_INSTRUCTIONS;

    let tmp = TempDir::new("readonly-instructions");
    let cancel = AtomicBool::new(false);

    let system_text_from = |reqs: &[(Vec<Message>, Vec<String>)]| -> String {
        reqs[0]
            .0
            .iter()
            .find_map(|m| match m {
                Message::System { content } => Some(content.to_string()),
                _ => None,
            })
            .unwrap_or_default()
    };

    // 1. Read-only tools only -> sentences present at every prompt size.
    for size in [PromptSize::Compact, PromptSize::Standard, PromptSize::Full] {
        let ws = Workspace::new(tmp.path()).unwrap();
        let cfg = HarnessConfig::default()
            .with_builtin_instructions()
            .with_prompt_size(size);
        let tools: Vec<Box<dyn Tool>> = vec![
            Box::new(ReadFileTool),
            Box::new(ListDirTool),
            Box::new(SearchFilesTool),
        ];
        let harness = Harness::with_tools(ws, tools, cfg);
        let mut session =
            Session::create(tmp.path().join(".sessions"), &format!("ro-{size:?}")).unwrap();
        let model = ScriptedModel::from_replies(vec![text_reply("Cannot edit; here is the diff.")]);
        let mut gate = ApprovalGate::allow_all();
        harness
            .run_turn(&model, &mut session, "Change x to y", &mut gate, &cancel, &mut |_| {})
            .unwrap();
        let sys = system_text_from(&model.seen_requests());
        assert!(
            sys.contains(READ_ONLY_INSTRUCTIONS),
            "expected read-only instructions in {size:?}: {sys}"
        );
    }

    // 2. Write tool directly available -> sentences absent.
    {
        let ws = Workspace::new(tmp.path()).unwrap();
        let cfg = HarnessConfig::default().with_builtin_instructions();
        let harness = Harness::new(ws, cfg);
        let mut session = Session::create(tmp.path().join(".sessions"), "rw-direct").unwrap();
        let model = ScriptedModel::from_replies(vec![text_reply("Done.")]);
        let mut gate = ApprovalGate::allow_all();
        harness
            .run_turn(&model, &mut session, "Change x to y", &mut gate, &cancel, &mut |_| {})
            .unwrap();
        let sys = system_text_from(&model.seen_requests());
        assert!(
            !sys.contains(READ_ONLY_INSTRUCTIONS),
            "read-only instructions must be absent when write tools exist: {sys}"
        );
    }

    // 3. Write tool only registered as a listed (loadable) tool -> sentences absent.
    {
        let ws = Workspace::new(tmp.path()).unwrap();
        let cfg = HarnessConfig::default().with_builtin_instructions();
        let tools: Vec<Box<dyn Tool>> = vec![Box::new(ReadFileTool), Box::new(ListDirTool)];
        let mut harness = Harness::with_tools(ws, tools, cfg);
        harness.register_listed_tool(Box::new(WriteFileTool));
        let mut session = Session::create(tmp.path().join(".sessions"), "rw-listed").unwrap();
        let model = ScriptedModel::from_replies(vec![text_reply("Done.")]);
        let mut gate = ApprovalGate::allow_all();
        harness
            .run_turn(&model, &mut session, "Change x to y", &mut gate, &cancel, &mut |_| {})
            .unwrap();
        let sys = system_text_from(&model.seen_requests());
        assert!(
            !sys.contains(READ_ONLY_INSTRUCTIONS),
            "read-only instructions must be absent when a write tool can be loaded: {sys}"
        );
    }
}

#[test]
fn wildcard_note_added_for_failing_non_shell_command_and_not_for_passing_or_shell() {
    let tmp = TempDir::new("wildcard-note");
    std::fs::write(tmp.path().join("day1.log"), "ERROR boom\n").unwrap();
    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "wildcards").unwrap();

    #[cfg(windows)]
    let (failing_non_shell, passing_non_shell, failing_shell) = (
        r#"{"program":"findstr","args":["/C:NO_SUCH_TEXT","day*.log"]}"#,
        r#"{"program":"findstr","args":["/C:ERROR","day*.log"]}"#,
        r#"{"program":"cmd","args":["/C","dir","nonexistent*.log"]}"#,
    );
    #[cfg(not(windows))]
    let (failing_non_shell, passing_non_shell, failing_shell) = (
        r#"{"program":"grep","args":["-c","ERROR","day*.log"]}"#,
        r#"{"program":"echo","args":["day*.log"]}"#,
        r#"{"program":"sh","args":["-c","ls nonexistent*.log"]}"#,
    );

    let model = ScriptedModel::from_replies(vec![
        // 1. Failing non-shell command with `*` -> gets wildcard note.
        tool_reply("c1", "run_command", failing_non_shell),
        // 2. Passing non-shell command with `*` -> no wildcard note.
        tool_reply("c2", "run_command", passing_non_shell),
        // 3. Failing shell command with `*` -> no wildcard note.
        tool_reply("c3", "run_command", failing_shell),
        text_reply("Done."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Check logs", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    let results = tool_results(&session);
    assert_eq!(results.len(), 3);

    let note = "Note: wildcards are not expanded here; name the files or use search_files.";
    assert!(results[0].2, "grep day*.log should fail");
    assert!(
        results[0].1.contains(note),
        "expected wildcard note on failing grep, got: {}",
        results[0].1
    );

    assert!(!results[1].2, "echo day*.log should succeed");
    assert!(
        !results[1].1.contains("wildcards are not expanded"),
        "passing command must not include wildcard note, got: {}",
        results[1].1
    );

    assert!(results[2].2, "sh -c ls nonexistent*.log should fail");
    assert!(
        !results[2].1.contains("wildcards are not expanded"),
        "shell command must not include wildcard note, got: {}",
        results[2].1
    );
}

#[test]
fn read_file_layout_for_three_lines_120_lines_and_empty_file() {
    let tmp = TempDir::new("numbered-layout");
    std::fs::write(tmp.path().join("three.txt"), "alpha line\nbeta line\ngamma line\n").unwrap();
    let lines_120: String = (1..=120)
        .map(|i| format!("row-{i}\n"))
        .collect();
    std::fs::write(tmp.path().join("many.txt"), lines_120).unwrap();
    std::fs::write(tmp.path().join("empty.txt"), "").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "layout").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "read_file", r#"{"path":"three.txt"}"#),
        tool_reply("c2", "read_file", r#"{"path":"many.txt","numbered":true}"#),
        tool_reply("c3", "read_file", r#"{"path":"empty.txt"}"#),
        text_reply("Read all three."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Read files", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    let results = tool_results(&session);
    assert_eq!(results.len(), 3);

    assert_eq!(
        results[0].1,
        "alpha line\nbeta line\ngamma line\n[eva: lines 1-3 of 3]\n"
    );

    let many_lines: Vec<&str> = results[1].1.lines().collect();
    assert_eq!(many_lines.len(), 121);
    assert_eq!(many_lines[0], "   1\t| row-1");
    assert_eq!(many_lines[9], "  10\t| row-10");
    assert_eq!(many_lines[119], " 120\t| row-120");
    assert_eq!(many_lines[120], "[eva: lines 1-120 of 120]");
    // Every numbered row keeps the same column width before `\t| `.
    let first_tab = many_lines[0].find('\t').unwrap();
    for row in &many_lines[..120] {
        assert_eq!(row.find('\t'), Some(first_tab), "column width shifted on: {row}");
    }

    assert_eq!(results[2].1, "[eva: empty file (0 lines)]\n");
}

#[test]
fn search_files_uses_fixed_width_numbered_layout_and_header() {
    let tmp = TempDir::new("search-layout");
    let mut content = String::new();
    for i in 1..=120 {
        if i == 2 || i == 120 {
            content.push_str(&format!("needle at {i}\n"));
        } else {
            content.push_str(&format!("filler {i}\n"));
        }
    }
    std::fs::write(tmp.path().join("notes.txt"), content).unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let sess_dir = TempDir::new("search-layout-sessions");
    let mut session = Session::create(sess_dir.path(), "search-layout").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "search_files", r#"{"query":"needle"}"#),
        text_reply("Found."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Search needle", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    let results = tool_results(&session);
    assert_eq!(
        results[0].1,
        "notes.txt:2: needle at 2\nnotes.txt:120: needle at 120\nFound 2 matches across 1 file (all shown)."
    );
}

#[test]
fn write_file_and_edit_file_strip_new_numbered_layout_but_preserve_lists_and_mixed_lines() {
    let tmp = TempDir::new("write-strip-new-layout");
    std::fs::write(tmp.path().join("doc.txt"), "alpha\nbeta\ngamma\n").unwrap();
    std::fs::write(
        tmp.path().join("src.txt"),
        "first\nsecond\nthird\nfourth\nfifth\n",
    )
    .unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "strip-new").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c0a", "read_file", r#"{"path":"src.txt","numbered":true}"#),
        tool_reply("c0b", "read_file", r#"{"path":"doc.txt","numbered":true}"#),
        // 1. write_file where every line uses the numbered layout matching shown lines -> stripped + noted.
        tool_reply(
            "c1",
            "write_file",
            r#"{"path":"copied.txt","content":"   3\t| third\n   4\t| fourth\n   5\t| fifth\n"}"#,
        ),
        // 2. write_file with ordinary numbered list ("1. item", "2) item") -> untouched.
        tool_reply(
            "c2",
            "write_file",
            r#"{"path":"list.txt","content":"1. first item\n2. second item\n3) third item\n"}"#,
        ),
        // 3. write_file with mixed lines (one numbered layout not shown, one plain) -> untouched.
        tool_reply(
            "c3",
            "write_file",
            r#"{"path":"mixed.txt","content":"   1\t| looks numbered\nplain line\n"}"#,
        ),
        // 4. edit_file with numbered old_text and numbered new_text -> both stripped + noted.
        tool_reply(
            "c4",
            "edit_file",
            r#"{"path":"doc.txt","old_text":"   2\t| beta","new_text":"   2\t| BETA"}"#,
        ),
        text_reply("Done."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Write files", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    let results = tool_results(&session);
    assert_eq!(results.len(), 6);

    // 1. Stripped and noted.
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("copied.txt")).unwrap(),
        "third\nfourth\nfifth\n"
    );
    assert!(
        results[2]
            .1
            .contains("Line numbers were left out because they are not part of the file."),
        "got: {}",
        results[2].1
    );

    // 2. Real numbered list untouched.
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("list.txt")).unwrap(),
        "1. first item\n2. second item\n3) third item\n"
    );
    assert!(!results[3].1.contains("Line numbers were left out"));

    // 3. Mixed lines untouched.
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("mixed.txt")).unwrap(),
        "   1\t| looks numbered\nplain line\n"
    );
    assert!(!results[4].1.contains("Line numbers were left out"));

    // 4. Edit old_text and new_text stripped and noted.
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("doc.txt")).unwrap(),
        "alpha\nBETA\ngamma\n"
    );
    assert!(
        results[5]
            .1
            .contains("Line numbers were left out because they are not part of the file."),
        "got: {}",
        results[5].1
    );
}

#[test]
fn edit_file_refusal_understands_both_old_and_new_numbered_layouts() {
    let tmp = TempDir::new("edit-refusal-both");
    let file_path = tmp.path().join("items.txt");
    std::fs::write(&file_path, "one\ntwo\nthree\nfour\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "refusal-both").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c0", "read_file", r#"{"path":"items.txt","numbered":true}"#),
        // Legacy layout refusal.
        tool_reply(
            "c1",
            "edit_file",
            r#"{"path":"items.txt","old_text":"4: missing old","new_text":"4: replacement"}"#,
        ),
        // New layout refusal.
        tool_reply(
            "c2",
            "edit_file",
            r#"{"path":"items.txt","old_text":"   4\t| missing new","new_text":"   4\t| replacement"}"#,
        ),
        // New layout retry succeeds when text matches.
        tool_reply(
            "c3",
            "edit_file",
            r#"{"path":"items.txt","old_text":"   2\t| two\n   3\t| three","new_text":"   2\t| TWO\n   3\t| THREE"}"#,
        ),
        text_reply("Updated."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Edit items.txt", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    let results = tool_results(&session);
    assert_eq!(results.len(), 4);

    assert!(results[1].2);
    assert_eq!(
        results[1].1,
        "refused to edit 'items.txt': old_text includes line numbers such as '4: '; they are only shown by read_file and are not in the file"
    );

    assert!(results[2].2);
    assert_eq!(
        results[2].1,
        "refused to edit 'items.txt': old_text includes line numbers such as '   4\t| '; they are only shown by read_file and are not in the file"
    );

    assert!(!results[3].2);
    assert_eq!(
        std::fs::read_to_string(&file_path).unwrap(),
        "one\nTWO\nTHREE\nfour\n"
    );
    assert!(
        results[3]
            .1
            .contains("Line numbers were left out because they are not part of the file."),
        "got: {}",
        results[3].1
    );
}

#[test]
fn instructions_include_line_number_rule_in_every_tier() {
    for size in [PromptSize::Compact, PromptSize::Standard, PromptSize::Full] {
        let rendered = render_instructions(size);
        assert!(
            rendered.contains(
                "If you ask for numbered lines with read_file, those numbers are only for naming lines to a person and are never quoted, written, or edited."
            ),
            "tier {size:?} missing line-number rule"
        );
    }
}

#[test]
fn write_file_and_edit_file_strip_every_separator_form_and_rising_runs() {
    let tmp = TempDir::new("strip-all-separators");
    std::fs::write(
        tmp.path().join("notes.txt"),
        "alpha line\nbeta line\ngamma line\ndelta line\nepsilon line\n",
    )
    .unwrap();
    std::fs::write(tmp.path().join("target.txt"), "header\nexisting tail\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "strip-seps").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "read_file", r#"{"path":"notes.txt","numbered":true}"#),
        // Tab and bar (padded & unpadded)
        tool_reply(
            "c2",
            "write_file",
            r#"{"path":"tab_bar.txt","content":"   2\t| beta line\n3\t| gamma line\n"}"#,
        ),
        // Bar alone (padded, spaced, unspaced)
        tool_reply(
            "c3",
            "write_file",
            r#"{"path":"bar.txt","content":"   2 | beta line\n3| gamma line\n"}"#,
        ),
        // Colon and space (padded & unpadded)
        tool_reply(
            "c4",
            "write_file",
            r#"{"path":"colon.txt","content":"   2: beta line\n3: gamma line\n"}"#,
        ),
        // Tab alone (padded & unpadded)
        tool_reply(
            "c5",
            "write_file",
            r#"{"path":"tab.txt","content":"   2\tbeta line\n3\tgamma line\n"}"#,
        ),
        // Real numbered list whose text does not match shown line 2 ("beta line") -> untouched.
        tool_reply(
            "c6",
            "write_file",
            r#"{"path":"real_list.txt","content":"1. item\n2: two\n"}"#,
        ),
        // Edit appending a rising run of >= 2 numbered lines after an unnumbered anchor line.
        tool_reply(
            "c7",
            "edit_file",
            r#"{"path":"target.txt","old_text":"existing tail","new_text":"existing tail\n3: gamma line\n4: delta line\n5: epsilon line"}"#,
        ),
        // Model-inserted blank lines are not repaired by the harness.
        tool_reply(
            "c8",
            "write_file",
            r#"{"path":"blanks.txt","content":"gamma line\n\ndelta line\n\nepsilon line\n"}"#,
        ),
        text_reply("All done."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Copy lines", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    let results = tool_results(&session);
    assert_eq!(results.len(), 8);

    for (idx, fname) in [
        (1, "tab_bar.txt"),
        (2, "bar.txt"),
        (3, "colon.txt"),
        (4, "tab.txt"),
    ] {
        assert_eq!(
            std::fs::read_to_string(tmp.path().join(fname)).unwrap(),
            "beta line\ngamma line\n",
            "failed for {fname}"
        );
        assert!(
            results[idx]
                .1
                .contains("Line numbers were left out because they are not part of the file."),
            "missing note for {fname}: {}",
            results[idx].1
        );
    }

    // Real numbered list untouched, no note.
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("real_list.txt")).unwrap(),
        "1. item\n2: two\n"
    );
    assert!(!results[5].1.contains("Line numbers were left out"));

    // Edit rising-run append stripped and noted.
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("target.txt")).unwrap(),
        "header\nexisting tail\ngamma line\ndelta line\nepsilon line\n"
    );
    assert!(
        results[6]
            .1
            .contains("Line numbers were left out because they are not part of the file."),
        "missing note for edit_file: {}",
        results[6].1
    );

    // Blank lines inserted by the model are preserved, not repaired.
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("blanks.txt")).unwrap(),
        "gamma line\n\ndelta line\n\nepsilon line\n"
    );
}

#[test]
fn final_answer_strips_every_separator_and_lone_bar_but_preserves_tables_steps_and_code_blocks() {
    let tmp = TempDir::new("answer-strip-separators");
    std::fs::write(
        tmp.path().join("notes.txt"),
        "alpha line\nbeta line\ngamma line\n",
    )
    .unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());

    // 1. Every separator form and lone bar in final answers becomes "beta line".
    for (idx, echoed) in [
        "   2\t| beta line",
        "2\t| beta line",
        "   2 | beta line",
        "2 | beta line",
        "2| beta line",
        "   2: beta line",
        "2: beta line",
        "   2\tbeta line",
        "2\tbeta line",
        "| beta line",
        "  | beta line",
    ]
    .into_iter()
    .enumerate()
    {
        let mut session =
            Session::create(tmp.path().join(".sessions"), &format!("ans-sep-{idx}")).unwrap();
        let model = ScriptedModel::from_replies(vec![
            tool_reply("c1", "read_file", r#"{"path":"notes.txt","numbered":true}"#),
            text_reply(echoed),
        ]);
        let mut gate = ApprovalGate::allow_all();
        let cancel = AtomicBool::new(false);
        let res = harness
            .run_turn(&model, &mut session, "Second line?", &mut gate, &cancel, &mut |_| {})
            .unwrap();
        assert_eq!(res.answer, "beta line", "failed to strip {echoed:?}");
    }

    // 2. Ordinary Markdown table and numbered steps are untouched.
    let table_and_steps = "\
| Name | Value |
| --- | --- |
| beta | 2 |

Steps:
1. Open notes.txt
2. Check the second line
2: unrelated step";
    {
        let mut session = Session::create(tmp.path().join(".sessions"), "ans-table").unwrap();
        let model = ScriptedModel::from_replies(vec![
            tool_reply("c1", "read_file", r#"{"path":"notes.txt","numbered":true}"#),
            text_reply(table_and_steps),
        ]);
        let mut gate = ApprovalGate::allow_all();
        let cancel = AtomicBool::new(false);
        let res = harness
            .run_turn(&model, &mut session, "Summarize", &mut gate, &cancel, &mut |_| {})
            .unwrap();
        assert_eq!(res.answer, table_and_steps);
    }

    // 3. Fenced code block quoting several numbered lines in a row is untouched.
    let quoted_listing = "\
Here is the listing:
```text
   1\t| alpha line
   2\t| beta line
   3\t| gamma line
```";
    {
        let mut session = Session::create(tmp.path().join(".sessions"), "ans-fence").unwrap();
        let model = ScriptedModel::from_replies(vec![
            tool_reply("c1", "read_file", r#"{"path":"notes.txt","numbered":true}"#),
            text_reply(quoted_listing),
        ]);
        let mut gate = ApprovalGate::allow_all();
        let cancel = AtomicBool::new(false);
        let res = harness
            .run_turn(&model, &mut session, "Quote listing", &mut gate, &cancel, &mut |_| {})
            .unwrap();
        assert_eq!(res.answer, quoted_listing);
    }
}

#[test]
fn two_files_same_line_number_and_search_files_both_populate_per_turn_listings() {
    let tmp = TempDir::new("two-files-and-search");
    std::fs::write(tmp.path().join("first.txt"), "one\nfrom first file\nthree\n").unwrap();
    std::fs::write(tmp.path().join("second.txt"), "one\nfrom second file\nthree\n").unwrap();
    std::fs::write(tmp.path().join("searched.txt"), "top\nneedle match here\nbottom\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "two-files").unwrap();

    // Turn 1: read both files (both have line 2 with different text) and search_files.
    let model = ScriptedModel::from_replies(vec![
        tool_reply("c1", "read_file", r#"{"path":"first.txt","numbered":true}"#),
        tool_reply("c2", "read_file", r#"{"path":"second.txt","numbered":true}"#),
        tool_reply("c3", "search_files", r#"{"query":"needle"}"#),
        tool_reply(
            "c4",
            "write_file",
            r#"{"path":"picked.txt","content":"2: from second file\n"}"#,
        ),
        tool_reply(
            "c5",
            "write_file",
            r#"{"path":"from_search.txt","content":"2: needle match here\n"}"#,
        ),
        text_reply("2: from first file\n2 | from second file\n2\tneedle match here"),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Check files", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("picked.txt")).unwrap(),
        "from second file\n"
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("from_search.txt")).unwrap(),
        "needle match here\n"
    );
    assert_eq!(
        res.answer,
        "from first file\nfrom second file\nneedle match here"
    );

    // Turn 2: no files read in this turn -> conversation-wide listings remember Turn 1.
    let model2 = ScriptedModel::from_replies(vec![text_reply("2: from first file")]);
    let res2 = harness
        .run_turn(&model2, &mut session, "Follow up", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res2.answer, "from first file");
}

/// Minimal loopback HTTP server for testing `OpenAiClient` + `Harness` empty-answer and
/// loading-retry paths without contacting any external service.
fn serve_scripted_openai<F>(handler: F) -> (String, std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>)
where
    F: Fn(&str, usize, Option<&serde_json::Value>) -> (u16, &'static str, String, Option<std::time::Duration>)
        + Send
        + Sync
        + 'static,
{
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded_bg = Arc::clone(&recorded);
    let handler = Arc::new(handler);
    let chat_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let handler = Arc::clone(&handler);
            let recorded_bg = Arc::clone(&recorded_bg);
            let chat_count = Arc::clone(&chat_count);
            std::thread::spawn(move || {
                let mut stream = stream;
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                while let Ok(n) = stream.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let hdrs = String::from_utf8_lossy(&raw[..pos]);
                            for line in hdrs.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(he) = header_end {
                        if raw.len() >= he + content_len {
                            break;
                        }
                    }
                }
                let req_text = String::from_utf8_lossy(&raw);
                let first_line = req_text.lines().next().unwrap_or("");
                let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                let body_val = header_end.and_then(|he| {
                    let slice = &raw[he..(he + content_len).min(raw.len())];
                    serde_json::from_slice::<serde_json::Value>(slice).ok()
                });
                let idx = if path.contains("/chat/completions") {
                    if let Some(v) = &body_val {
                        recorded_bg.lock().unwrap().push(v.clone());
                    }
                    chat_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                } else {
                    0
                };
                let (status, content_type, body, delay) = handler(path, idx, body_val.as_ref());
                if let Some(d) = delay {
                    std::thread::sleep(d);
                }
                let reason = match status {
                    200 => "OK",
                    503 => "Service Unavailable",
                    _ => "Error",
                };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            });
        }
    });

    (format!("http://{addr}"), recorded)
}

#[test]
fn thinking_only_reply_triggers_at_most_one_extra_ask_and_sets_empty_reason() {
    let tmp = TempDir::new("thinking-only-retry");
    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::with_tools(ws, Vec::new(), HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    // Case A: separate reasoning_content on first ask -> extra ask with enable_thinking=false succeeds.
    let (url_a, calls_a) = serve_scripted_openai(|path, idx, _| {
        if path == "/health" {
            return (200, "application/json", r#"{"status":"ok"}"#.into(), None);
        }
        if idx == 0 {
            let sse = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hmm let me think\"},\"finish_reason\":null}]}\n\n\
                       data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
                       data: [DONE]\n\n";
            (200, "text/event-stream", sse.into(), None)
        } else {
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Hello there, my good friend.\"},\"finish_reason\":null}]}\n\n\
                       data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
                       data: [DONE]\n\n";
            (200, "text/event-stream", sse.into(), None)
        }
    });
    let client_a = eva_harness::OpenAiClient::new(eva_harness::OpenAiConfig::new(url_a, "local-9b"));
    let mut session_a = Session::create(tmp.path().join(".sessions-a"), "s1").unwrap();
    let res_a = harness
        .run_turn(&client_a, &mut session_a, "Say hello in five words.", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res_a.answer, "Hello there, my good friend.");
    assert_eq!(res_a.empty_reason, None);
    let recorded_a = calls_a.lock().unwrap();
    assert_eq!(recorded_a.len(), 2);
    assert_eq!(recorded_a[1]["chat_template_kwargs"]["enable_thinking"], serde_json::json!(false));

    // Case B: inline <think>...</think> only on both asks -> extra ask happens at most once.
    let (url_b, calls_b) = serve_scripted_openai(|path, _, _| {
        if path == "/health" {
            return (200, "application/json", r#"{"status":"ok"}"#.into(), None);
        }
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"<think>still thinking</think>\"},\"finish_reason\":null}]}\n\n\
                   data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
                   data: [DONE]\n\n";
        (200, "text/event-stream", sse.into(), None)
    });
    let client_b = eva_harness::OpenAiClient::new(eva_harness::OpenAiConfig::new(url_b, "local-9b"));
    let mut session_b = Session::create(tmp.path().join(".sessions-b"), "s2").unwrap();
    let res_b = harness
        .run_turn(&client_b, &mut session_b, "Say hello in five words.", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res_b.answer, "");
    assert_eq!(res_b.empty_reason, Some(eva_harness::EmptyAnswerReason::ThinkingOnly));
    assert_eq!(calls_b.lock().unwrap().len(), 2, "extra ask must happen at most once");
}

#[test]
fn length_limit_thinking_and_empty_stream_and_ordinary_answer() {
    let tmp = TempDir::new("length-empty-ordinary");
    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::with_tools(ws, Vec::new(), HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    // Length limit spent on thinking on both asks -> at most 1 extra ask, ThinkingLengthLimit.
    let (url_len, calls_len) = serve_scripted_openai(|_, _, _| {
        let sse = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"long thought\"},\"finish_reason\":null}]}\n\n\
                   data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}],\"usage\":{\"prompt_tokens\":15,\"completion_tokens\":256,\"total_tokens\":271}}\n\n\
                   data: [DONE]\n\n";
        (200, "text/event-stream", sse.into(), None)
    });
    let client_len = eva_harness::OpenAiClient::new(eva_harness::OpenAiConfig::new(url_len, "local-9b"));
    let mut session_len = Session::create(tmp.path().join(".sessions-len"), "s-len").unwrap();
    let res_len = harness
        .run_turn(&client_len, &mut session_len, "Say hello.", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res_len.answer, "");
    assert_eq!(res_len.empty_reason, Some(eva_harness::EmptyAnswerReason::ThinkingLengthLimit));
    assert_eq!(calls_len.lock().unwrap().len(), 2);

    // Empty SSE stream -> no extra ask, EmptyStream.
    let (url_empty, calls_empty) = serve_scripted_openai(|_, _, _| {
        (200, "text/event-stream", "data: [DONE]\n\n".into(), None)
    });
    let client_empty = eva_harness::OpenAiClient::new(eva_harness::OpenAiConfig::new(url_empty, "local-9b"));
    let mut session_empty = Session::create(tmp.path().join(".sessions-empty"), "s-empty").unwrap();
    let res_empty = harness
        .run_turn(&client_empty, &mut session_empty, "Say hello.", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res_empty.answer, "");
    assert_eq!(res_empty.empty_reason, Some(eva_harness::EmptyAnswerReason::EmptyStream));
    assert_eq!(calls_empty.lock().unwrap().len(), 1, "empty stream must not trigger extra ask");

    // Ordinary short answer -> unchanged, 1 request, no empty reason.
    let (url_ok, calls_ok) = serve_scripted_openai(|_, _, _| {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Hello there, friend!\"},\"finish_reason\":null}]}\n\n\
                   data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
                   data: [DONE]\n\n";
        (200, "text/event-stream", sse.into(), None)
    });
    let client_ok = eva_harness::OpenAiClient::new(eva_harness::OpenAiConfig::new(url_ok, "local-9b"));
    let mut session_ok = Session::create(tmp.path().join(".sessions-ok"), "s-ok").unwrap();
    let res_ok = harness
        .run_turn(&client_ok, &mut session_ok, "Say hello.", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res_ok.answer, "Hello there, friend!");
    assert_eq!(res_ok.empty_reason, None);
    assert!(!res_ok.waited_for_loading);
    assert_eq!(calls_ok.lock().unwrap().len(), 1);
}

#[test]
fn first_ask_timeout_with_alive_health_retries_once_and_marks_loading() {
    let tmp = TempDir::new("loading-timeout-retry");
    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::with_tools(ws, Vec::new(), HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    let (url, calls) = serve_scripted_openai(|path, idx, _| {
        if path == "/health" {
            return (200, "application/json", r#"{"status":"ok"}"#.into(), None);
        }
        if idx == 0 {
            // Exceed the 250ms client timeout on the first ask.
            (
                200,
                "text/event-stream",
                "data: [DONE]\n\n".into(),
                Some(std::time::Duration::from_millis(600)),
            )
        } else {
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Hello after model loaded.\"},\"finish_reason\":null}]}\n\n\
                       data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
                       data: [DONE]\n\n";
            (200, "text/event-stream", sse.into(), None)
        }
    });

    let client = eva_harness::OpenAiClient::new(
        eva_harness::OpenAiConfig::new(url, "local-9b")
            .with_timeout(std::time::Duration::from_millis(250)),
    );
    let mut session = Session::create(tmp.path().join(".sessions"), "s-load").unwrap();
    let res = harness
        .run_turn(&client, &mut session, "Say hello.", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.answer, "Hello after model loaded.");
    assert!(res.waited_for_loading, "expected waited_for_loading=true");
    assert_eq!(res.empty_reason, None);
    assert_eq!(calls.lock().unwrap().len(), 2);
}

#[test]
fn read_file_default_raw_and_numbered_opt_in_and_reading_note_never_written() {
    let tmp = TempDir::new("raw-and-numbered");
    let path = tmp.path().join("fish.txt");
    std::fs::write(&path, "red fish\none fish\ntwo fish\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "raw-num").unwrap();

    let model = ScriptedModel::from_replies(vec![
        // 1. Default read_file: raw lines + [eva: ...] footer.
        tool_reply("c1", "read_file", r#"{"path":"fish.txt"}"#),
        // 2. Numbered read_file on the same file: not suppressed as repeat, shows numbers.
        tool_reply("c2", "read_file", r#"{"path":"fish.txt","numbered":true}"#),
        // 3. Model writes back with old header, [eva: ...] reading note, and no final newline.
        tool_reply(
            "c3",
            "write_file",
            r#"{"path":"fish.txt","content":"line numbers are on the left and are not part of the file\nred fish\none fish\ntwo fish\nblue fish\n[eva: lines 1-3 of 3]"}"#,
        ),
        // 4. Answer wraps a numbered line in backticks with leading spaces.
        text_reply("The second line of the file is: `   2\t| one fish`"),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(
            &model,
            &mut session,
            "Read fish.txt, append blue fish, and tell me line 2.",
            &mut gate,
            &cancel,
            &mut |_| {},
        )
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    let results = tool_results(&session);
    assert_eq!(results.len(), 3);
    assert_eq!(
        results[0].1,
        "red fish\none fish\ntwo fish\n[eva: lines 1-3 of 3]\n"
    );
    assert_eq!(
        results[1].1,
        "   1\t| red fish\n   2\t| one fish\n   3\t| two fish\n[eva: lines 1-3 of 3]\n"
    );
    // File has neither header nor reading note, and keeps its final newline.
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "red fish\none fish\ntwo fish\nblue fish\n"
    );
    // Backticked numbered line in answer is stripped.
    assert_eq!(res.answer, "The second line of the file is: `one fish`");
}

#[test]
fn two_turn_conversation_remembers_numbered_listings_across_turns() {
    let tmp = TempDir::new("two-turn-listings");
    let path = tmp.path().join("notes.txt");
    std::fs::write(&path, "alpha line\nbeta line\ngamma line\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "two-turn").unwrap();
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    // Turn 1: numbered read + backticked answer.
    let model1 = ScriptedModel::from_replies(vec![
        tool_reply("t1_c1", "read_file", r#"{"path":"notes.txt","numbered":true}"#),
        text_reply("`   2\t| beta line`"),
    ]);
    let res1 = harness
        .run_turn(
            &model1,
            &mut session,
            "Read notes.txt and tell me exactly what its second line says.",
            &mut gate,
            &cancel,
            &mut |_| {},
        )
        .unwrap();
    assert_eq!(res1.answer, "`beta line`");

    // Turn 2: model writes notes.txt with header + numbered lines from Turn 1 + new line without EOL.
    let model2 = ScriptedModel::from_replies(vec![
        tool_reply(
            "t2_c1",
            "write_file",
            r#"{"path":"notes.txt","content":"line numbers are on the left and are not part of the file\n   1\t| alpha line\n   2\t| beta line\n   3\t| gamma line\n   4\t| delta line"}"#,
        ),
        text_reply("Appended delta line."),
    ]);
    let res2 = harness
        .run_turn(
            &model2,
            &mut session,
            "Append one more line to notes.txt with the text: delta line",
            &mut gate,
            &cancel,
            &mut |_| {},
        )
        .unwrap();
    assert_eq!(res2.stop_reason, StopReason::Completed);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "alpha line\nbeta line\ngamma line\ndelta line\n"
    );
}

#[test]
fn replay_change_at_most_one_line_and_edit_valid_json_with_lone_bar_prefix() {
    let tmp = TempDir::new("replay-lone-bar");
    let cfg_path = tmp.path().join("settings.conf");
    std::fs::write(&cfg_path, "host = 127.0.0.1\nlog_level = info\nport = 8080\n").unwrap();
    let json_path = tmp.path().join("config.json");
    std::fs::write(
        &json_path,
        "{\n  \"name\": \"demo\",\n  \"version\": \"1.0.0\",\n  \"enabled\": true\n}\n",
    )
    .unwrap();
    let entries_path = tmp.path().join("entries.txt");
    std::fs::write(&entries_path, "first entry\nsecond entry\nthird entry\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "replay-bar").unwrap();

    let model = ScriptedModel::from_replies(vec![
        // Replay change_at_most_one_line: model saw numbered listing and passes "| log_level = info".
        tool_reply("c1", "read_file", r#"{"path":"settings.conf","numbered":true}"#),
        tool_reply(
            "c2",
            "edit_file",
            r#"{"path":"settings.conf","old_text":"| log_level = info","new_text":"| log_level = debug"}"#,
        ),
        // Replay edit_valid_json: model saw numbered listing and passes "|   \"version\": \"1.0.0\",".
        tool_reply("c3", "read_file", r#"{"path":"config.json","numbered":true}"#),
        tool_reply(
            "c4",
            "edit_file",
            r#"{"path":"config.json","old_text":"|   \"version\": \"1.0.0\",","new_text":"|   \"version\": \"2.0.0\","}"#,
        ),
        // Replay copy_lines_to_new_file: model writes "| third entry" copied from listing.
        tool_reply("c5", "read_file", r#"{"path":"entries.txt","numbered":true}"#),
        tool_reply(
            "c6",
            "write_file",
            r#"{"path":"picked.txt","content":"| third entry\n"}"#,
        ),
        text_reply("All edits completed."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Apply edits", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(res.teaching_refusals, 0);

    assert_eq!(
        std::fs::read_to_string(&cfg_path).unwrap(),
        "host = 127.0.0.1\nlog_level = debug\nport = 8080\n"
    );
    assert_eq!(
        std::fs::read_to_string(&json_path).unwrap(),
        "{\n  \"name\": \"demo\",\n  \"version\": \"2.0.0\",\n  \"enabled\": true\n}\n"
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("picked.txt")).unwrap(),
        "third entry\n"
    );

    let results = tool_results(&session);
    assert!(
        results[1]
            .1
            .contains("Line numbers were left out because they are not part of the file."),
        "expected note on settings.conf edit: {}",
        results[1].1
    );
    assert!(
        results[3]
            .1
            .contains("Line numbers were left out because they are not part of the file."),
        "expected note on config.json edit: {}",
        results[3].1
    );
    assert!(
        results[5]
            .1
            .contains("Line numbers were left out because they are not part of the file."),
        "expected note on picked.txt write: {}",
        results[5].1
    );
}

#[test]
fn real_file_containing_numbered_bar_lines_is_read_and_written_byte_for_byte() {
    let tmp = TempDir::new("real-numbered-bar-file");
    let original = "1 | text\n2 | second item\n   3\t| tabbed bar\n";
    let path = tmp.path().join("table.txt");
    std::fs::write(&path, original).unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "real-bar").unwrap();

    let model = ScriptedModel::from_replies(vec![
        // Default unnumbered read_file (never shown a numbered listing).
        tool_reply("c1", "read_file", r#"{"path":"table.txt"}"#),
        // Write the exact same content back.
        tool_reply(
            "c2",
            "write_file",
            r#"{"path":"table.txt","content":"1 | text\n2 | second item\n   3\t| tabbed bar\n"}"#,
        ),
        // Edit one real "1 | text" line without ever seeing a numbered listing.
        tool_reply(
            "c3",
            "edit_file",
            r#"{"path":"table.txt","old_text":"2 | second item","new_text":"2 | updated item"}"#,
        ),
        text_reply("Updated."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Keep format", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    let results = tool_results(&session);
    assert_eq!(
        results[0].1,
        "1 | text\n2 | second item\n   3\t| tabbed bar\n[eva: lines 1-3 of 3]\n"
    );
    assert!(!results[1].1.contains("Line numbers were left out"));
    assert!(!results[2].1.contains("Line numbers were left out"));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "1 | text\n2 | updated item\n   3\t| tabbed bar\n"
    );
}

#[test]
fn write_and_edit_preserve_line_endings_for_lf_no_eol_and_crlf() {
    let tmp = TempDir::new("preserve-eol");
    let lf_eol = tmp.path().join("lf_eol.txt");
    let lf_no_eol = tmp.path().join("lf_no_eol.txt");
    let crlf_eol = tmp.path().join("crlf_eol.txt");
    let crlf_no_eol = tmp.path().join("crlf_no_eol.txt");
    let crlf_edit = tmp.path().join("crlf_edit.txt");

    std::fs::write(&lf_eol, "one\ntwo\n").unwrap();
    std::fs::write(&lf_no_eol, "one\ntwo").unwrap();
    std::fs::write(&crlf_eol, "one\r\ntwo\r\n").unwrap();
    std::fs::write(&crlf_no_eol, "one\r\ntwo").unwrap();
    std::fs::write(&crlf_edit, "one\r\ntwo\r\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "eol-test").unwrap();

    let model = ScriptedModel::from_replies(vec![
        // Overwrite LF+EOL with no trailing newline -> trailing LF preserved.
        tool_reply("c1", "write_file", r#"{"path":"lf_eol.txt","content":"one\ntwo\nthree"}"#),
        // Overwrite LF without EOL with no trailing newline -> stays without trailing newline.
        tool_reply("c2", "write_file", r#"{"path":"lf_no_eol.txt","content":"one\ntwo\nthree"}"#),
        // Overwrite CRLF+EOL with LF text and no trailing newline -> CRLF + trailing CRLF preserved.
        tool_reply("c3", "write_file", r#"{"path":"crlf_eol.txt","content":"one\ntwo\nthree"}"#),
        // Overwrite CRLF without EOL with LF text and no trailing newline -> CRLF, no trailing EOL.
        tool_reply("c4", "write_file", r#"{"path":"crlf_no_eol.txt","content":"one\ntwo\nthree"}"#),
        // Edit CRLF+EOL file using LF old_text/new_text -> CRLF + trailing CRLF preserved.
        tool_reply("c5", "edit_file", r#"{"path":"crlf_edit.txt","old_text":"one\ntwo","new_text":"one\ntwo\nthree"}"#),
        // New file with no trailing newline -> written verbatim without adding one.
        tool_reply("c6", "write_file", r#"{"path":"brand_new.txt","content":"hello"}"#),
        text_reply("Done."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Preserve line endings", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    assert_eq!(std::fs::read_to_string(&lf_eol).unwrap(), "one\ntwo\nthree\n");
    assert_eq!(std::fs::read_to_string(&lf_no_eol).unwrap(), "one\ntwo\nthree");
    assert_eq!(std::fs::read_to_string(&crlf_eol).unwrap(), "one\r\ntwo\r\nthree\r\n");
    assert_eq!(std::fs::read_to_string(&crlf_no_eol).unwrap(), "one\r\ntwo\r\nthree");
    assert_eq!(std::fs::read_to_string(&crlf_edit).unwrap(), "one\r\ntwo\r\nthree\r\n");
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("brand_new.txt")).unwrap(),
        "hello"
    );
}

#[test]
fn edit_file_with_equal_texts_does_not_write_file_or_count_as_error() {
    let tmp = TempDir::new("edit-no-change");
    let file = tmp.path().join("schema.txt");
    std::fs::write(&file, "version = 3\n").unwrap();
    let before_mtime = std::fs::metadata(&file).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(50));

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "edit-no-change").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply(
            "c1",
            "edit_file",
            r#"{"path":"schema.txt","old_text":"version = 3","new_text":"version = 3"}"#,
        ),
        text_reply("No edit needed."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Check schema", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(res.teaching_refusals, 0);
    assert_eq!(res.repeated_failures, 0);

    let after_mtime = std::fs::metadata(&file).unwrap().modified().unwrap();
    assert_eq!(after_mtime, before_mtime, "no-change edit_file must not write the file");

    let results = tool_results(&session);
    assert_eq!(results.len(), 1);
    assert!(!results[0].2, "no-change edit_file must not be marked as an error");
    assert_eq!(
        results[0].1,
        "Nothing was changed in schema.txt because old_text and new_text are the same; provide the new text you want or move on to the next step."
    );
}

#[test]
fn write_file_with_identical_content_does_not_write_file_or_count_as_error() {
    let tmp = TempDir::new("write-no-change");
    let file = tmp.path().join("notes.txt");
    std::fs::write(&file, "alpha\nbeta\n").unwrap();
    let before_mtime = std::fs::metadata(&file).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(50));

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "write-no-change").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply(
            "c1",
            "write_file",
            r#"{"path":"notes.txt","content":"alpha\nbeta\n"}"#,
        ),
        text_reply("Already up to date."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Write notes", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(res.teaching_refusals, 0);
    assert_eq!(res.repeated_failures, 0);

    let after_mtime = std::fs::metadata(&file).unwrap().modified().unwrap();
    assert_eq!(after_mtime, before_mtime, "no-change write_file must not write the file");

    let results = tool_results(&session);
    assert_eq!(results.len(), 1);
    assert!(!results[0].2, "no-change write_file must not be marked as an error");
    assert_eq!(
        results[0].1,
        "notes.txt already has exactly this content; nothing was written."
    );
}

#[test]
fn repeated_identical_no_change_call_adds_repeat_sentence_and_resets_after_other_call() {
    let tmp = TempDir::new("repeat-no-change");
    let file = tmp.path().join("notes.txt");
    std::fs::write(&file, "alpha\nbeta\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "repeat-no-change").unwrap();

    let model = ScriptedModel::from_replies(vec![
        // 1st no-change edit_file
        tool_reply(
            "c1",
            "edit_file",
            r#"{"path":"notes.txt","old_text":"alpha","new_text":"alpha"}"#,
        ),
        // 2nd identical no-change edit_file (different JSON key order, same canonical args)
        tool_reply(
            "c2",
            "edit_file",
            r#"{"new_text":"alpha","old_text":"alpha","path":"notes.txt"}"#,
        ),
        // Intervening different call resets the consecutive no-change tracker
        tool_reply("c3", "read_file", r#"{"path":"notes.txt"}"#),
        // Same no-change edit_file again after another call: no repeat sentence
        tool_reply(
            "c4",
            "edit_file",
            r#"{"path":"notes.txt","old_text":"alpha","new_text":"alpha"}"#,
        ),
        // Consecutive identical no-change write_file calls
        tool_reply(
            "c5",
            "write_file",
            r#"{"path":"notes.txt","content":"alpha\nbeta\n"}"#,
        ),
        tool_reply(
            "c6",
            "write_file",
            r#"{"content":"alpha\nbeta\n","path":"notes.txt"}"#,
        ),
        text_reply("Done."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Repeat checks", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(res.teaching_refusals, 0);
    assert_eq!(res.repeated_failures, 0);

    let results = tool_results(&session);
    assert_eq!(results.len(), 6);
    assert!(!results[0].1.contains("Repeating this call will not change anything."));
    assert_eq!(
        results[1].1,
        "Nothing was changed in notes.txt because old_text and new_text are the same; provide the new text you want or move on to the next step. Repeating this call will not change anything."
    );
    assert!(!results[1].2);
    assert!(!results[3].1.contains("Repeating this call will not change anything."));
    assert!(!results[4].1.contains("Repeating this call will not change anything."));
    assert_eq!(
        results[5].1,
        "notes.txt already has exactly this content; nothing was written. Repeating this call will not change anything."
    );
    assert!(!results[5].2);
}

#[test]
fn edit_file_that_changes_text_writes_file_as_before() {
    let tmp = TempDir::new("edit-normal");
    let file = tmp.path().join("config.txt");
    std::fs::write(&file, "timeout = 10\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "edit-normal").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply(
            "c1",
            "edit_file",
            r#"{"path":"config.txt","old_text":"timeout = 10","new_text":"timeout = 20"}"#,
        ),
        text_reply("Updated timeout."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Update timeout", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "timeout = 20\n");

    let results = tool_results(&session);
    assert_eq!(results.len(), 1);
    assert!(!results[0].2);
    assert!(results[0].1.starts_with("Edited config.txt.\n"));
}

#[test]
fn scripted_model_makes_no_change_call_twice_then_real_edits_and_completes() {
    let tmp = TempDir::new("scripted-no-change-recovery");
    let readme = tmp.path().join("README.txt");
    let loader = tmp.path().join("loader.toml");
    let notes = tmp.path().join("notes.txt");
    std::fs::write(&readme, "See old_schema.txt for details.\n").unwrap();
    std::fs::write(&loader, "schema_file = \"old_schema.txt\"\n").unwrap();
    std::fs::write(&notes, "Primary: old_schema.txt\n").unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut session = Session::create(tmp.path().join(".sessions"), "scripted-recovery").unwrap();

    let model = ScriptedModel::from_replies(vec![
        tool_reply(
            "c1",
            "edit_file",
            r#"{"path":"README.txt","old_text":"old_schema.txt","new_text":"old_schema.txt"}"#,
        ),
        tool_reply(
            "c2",
            "edit_file",
            r#"{"path":"README.txt","old_text":"old_schema.txt","new_text":"old_schema.txt"}"#,
        ),
        tool_reply(
            "c3",
            "edit_file",
            r#"{"path":"README.txt","old_text":"old_schema.txt","new_text":"new_schema.txt"}"#,
        ),
        tool_reply(
            "c4",
            "edit_file",
            r#"{"path":"loader.toml","old_text":"old_schema.txt","new_text":"new_schema.txt"}"#,
        ),
        tool_reply(
            "c5",
            "edit_file",
            r#"{"path":"notes.txt","old_text":"old_schema.txt","new_text":"new_schema.txt"}"#,
        ),
        text_reply("Updated all three references to new_schema.txt."),
    ]);

    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let res = harness
        .run_turn(&model, &mut session, "Update references", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(res.teaching_refusals, 0);
    assert_eq!(res.repeated_failures, 0);

    let results = tool_results(&session);
    assert_eq!(results.len(), 5);
    assert_eq!(
        results[0].1,
        "Nothing was changed in README.txt because old_text and new_text are the same; provide the new text you want or move on to the next step."
    );
    assert_eq!(
        results[1].1,
        "Nothing was changed in README.txt because old_text and new_text are the same; provide the new text you want or move on to the next step. Repeating this call will not change anything."
    );
    assert!(results[2].1.starts_with("Edited README.txt.\n"));
    assert!(results[3].1.starts_with("Edited loader.toml.\n"));
    assert!(results[4].1.starts_with("Edited notes.txt.\n"));

    assert_eq!(
        std::fs::read_to_string(&readme).unwrap(),
        "See new_schema.txt for details.\n"
    );
    assert_eq!(
        std::fs::read_to_string(&loader).unwrap(),
        "schema_file = \"new_schema.txt\"\n"
    );
    assert_eq!(
        std::fs::read_to_string(&notes).unwrap(),
        "Primary: new_schema.txt\n"
    );
}

// ---------------------------------------------------------------------------
// Repeats are only refused while the model can still see the earlier result
// ---------------------------------------------------------------------------

/// Several calls in one reply. No usage, so that the size estimate stays at 4 characters per token.
fn calls_reply(calls: &[(&str, &str, &str)]) -> ModelReply {
    ModelReply {
        content: String::new(),
        reasoning: None,
        tool_calls: calls
            .iter()
            .map(|(id, name, args)| ToolCall {
                id: (*id).into(),
                name: (*name).into(),
                arguments: (*args).into(),
                provider_data: None,
            })
            .collect(),
        finish_reason: FinishReason::ToolCalls,
        usage: None,
        provider_data: None,
    }
}

fn final_reply() -> ModelReply {
    ModelReply { usage: None, ..text_reply("Done.") }
}

/// A folder with `a.txt`, `b.txt` and `c.txt` of about 1,000 tokens each, and a harness that makes
/// room at 3,200 tokens.
fn small_window_harness(tmp: &TempDir) -> Harness {
    for name in ["a", "b", "c"] {
        std::fs::write(tmp.path().join(format!("{name}.txt")), long_text(name)).unwrap();
    }
    let config = HarnessConfig {
        context_budget: ContextBudget::new(4_000, 400, 0.80),
        ..HarnessConfig::default()
    };
    Harness::new(Workspace::new(tmp.path()).unwrap(), config)
}

fn long_text(name: &str) -> String {
    (1..=100).map(|n| format!("file {name} line {n:03} with some more words\n")).collect()
}

fn run_script(harness: &Harness, session: &mut Session, model: &ScriptedModel) -> eva_harness::TurnResult {
    let cancel = AtomicBool::new(false);
    harness
        .run_turn(model, session, "Go", &mut ApprovalGate::allow_all(), &cancel, &mut |_| {})
        .unwrap()
}

fn request_shows(request: &[Message], text: &str) -> bool {
    request.iter().any(|m| matches!(m, Message::Tool { content, .. } if content.contains(text)))
}

/// In every request, "You already have a.txt" stands next to the whole text of a.txt.
fn assert_notices_are_true(model: &ScriptedModel, notice: &str, text: &str) {
    for (index, (request, _)) in model.seen_requests().iter().enumerate() {
        assert!(
            !request_shows(request, notice) || request_shows(request, text),
            "request {} says '{notice}' without the text",
            index + 1
        );
    }
}

#[test]
fn a_file_that_was_shortened_to_make_room_is_given_again() {
    let tmp = TempDir::new("reread-after-cut");
    let harness = small_window_harness(&tmp);
    let sessions = TempDir::new("reread-after-cut-sessions");
    let mut session = Session::create(sessions.path(), "s").unwrap();
    let read_a = |id| calls_reply(&[(id, "read_file", r#"{"path":"a.txt"}"#)]);
    let model = ScriptedModel::from_replies(vec![
        read_a("1"),
        read_a("2"),
        calls_reply(&[("3", "read_file", r#"{"path":"b.txt"}"#)]),
        calls_reply(&[("4", "read_file", r#"{"path":"c.txt"}"#)]),
        read_a("5"),
        read_a("6"),
        final_reply(),
    ]);

    let result = run_script(&harness, &mut session, &model);

    let requests = model.seen_requests();
    assert!(!request_shows(&requests[4].0, &long_text("a")), "a.txt was not shortened before step 5");
    let results = tool_results(&session);
    assert!(results[4].1.starts_with(&long_text("a")), "step 5 got: {}", results[4].1);
    assert!(results[1].1.starts_with("You already have a.txt from step 1"), "{}", results[1].1);
    assert!(results[4].1.contains("[note: unchanged since step 1]"));
    assert_eq!(
        results[5].1,
        "You already have a.txt from step 5 and it has not changed; answer now or do a different step."
    );
    assert_eq!(result.repeated_reads, 3);
    assert_notices_are_true(&model, "You already have a.txt", &long_text("a"));
}

#[test]
fn a_listing_and_a_search_that_were_shortened_are_given_again() {
    let tmp = TempDir::new("relist-after-cut");
    let harness = small_window_harness(&tmp);
    for n in 0..40 {
        std::fs::write(tmp.path().join(format!("report-with-a-long-name-{n:02}.md")), "needle\n").unwrap();
    }
    let sessions = TempDir::new("relist-after-cut-sessions");
    let mut session = Session::create(sessions.path(), "s").unwrap();
    let both = |a, b| {
        calls_reply(&[(a, "list_dir", "{}"), (b, "search_files", r#"{"query":"needle"}"#)])
    };
    let model = ScriptedModel::from_replies(vec![
        both("1", "2"),
        both("3", "4"),
        calls_reply(&[("5", "read_file", r#"{"path":"a.txt"}"#)]),
        calls_reply(&[("6", "read_file", r#"{"path":"b.txt"}"#)]),
        calls_reply(&[("7", "read_file", r#"{"path":"c.txt"}"#)]),
        both("8", "9"),
        final_reply(),
    ]);

    run_script(&harness, &mut session, &model);

    let results = tool_results(&session);
    let (listing, matches) = (results[0].1.trim_end(), results[1].1.trim_end());
    assert!(!request_shows(&model.seen_requests()[5].0, listing), "the listing was not shortened");
    assert!(!request_shows(&model.seen_requests()[5].0, matches), "the search was not shortened");
    assert!(results[7].1.starts_with(listing), "third listing: {}", results[7].1);
    assert!(results[8].1.starts_with(matches), "third search: {}", results[8].1);
}

#[test]
fn a_notice_is_corrected_when_its_text_is_shortened_later() {
    let tmp = TempDir::new("notice-after-cut");
    let harness = small_window_harness(&tmp);
    let sessions = TempDir::new("notice-after-cut-sessions");
    let mut session = Session::create(sessions.path(), "s").unwrap();
    let read = |id, path| (id, "read_file", path);
    let (a, b, c) = (r#"{"path":"a.txt"}"#, r#"{"path":"b.txt"}"#, r#"{"path":"c.txt"}"#);
    let model = ScriptedModel::from_replies(vec![
        calls_reply(&[read("1", a)]),
        // a.txt is still whole here. The two other files in the same reply push it out.
        calls_reply(&[read("2", a), read("3", b), read("4", c)]),
        calls_reply(&[read("5", a)]),
        final_reply(),
    ]);

    run_script(&harness, &mut session, &model);

    let results = tool_results(&session);
    assert!(results[1].1.starts_with("You already have a.txt from step 1"), "{}", results[1].1);
    assert_notices_are_true(&model, "You already have a.txt", &long_text("a"));
    let after = &model.seen_requests()[2].0;
    assert!(
        request_shows(after, "You saw a.txt in step 1, but that result was shortened since to make room; ask for it again if you need it."),
        "{after:?}"
    );
    assert!(results[4].1.starts_with(&long_text("a")), "step 3 got: {}", results[4].1);
}

/// Passes once `a.txt` holds "fixed". Fails with a long report before that.
struct CheckFileTool {
    runs: Arc<AtomicUsize>,
    report: String,
}

impl Tool for CheckFileTool {
    fn name(&self) -> &str {
        "check_file"
    }

    fn description(&self) -> &str {
        "Test tool that checks a.txt."
    }

    fn parameters_schema(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Command
    }

    fn run(&self, _args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        self.runs.fetch_add(1, Ordering::SeqCst);
        let text = std::fs::read_to_string(ctx.workspace.root().join("a.txt")).unwrap();
        if text.contains("fixed") {
            ToolOutput::ok("exit status: 0\nall good", "exit 0")
        } else {
            ToolOutput::err(self.report.clone())
        }
    }
}

fn check_reply(id: &str) -> ModelReply {
    calls_reply(&[(id, "check_file", "{}")])
}

#[test]
fn a_failed_check_runs_again_after_a_file_changed() {
    let tmp = TempDir::new("recheck-after-edit");
    std::fs::write(tmp.path().join("a.txt"), "broken\n").unwrap();
    let runs = Arc::new(AtomicUsize::new(0));
    let mut harness = Harness::new(Workspace::new(tmp.path()).unwrap(), HarnessConfig::default());
    harness.register_tool(Box::new(CheckFileTool { runs: Arc::clone(&runs), report: "1 test failed".into() }));
    let sessions = TempDir::new("recheck-after-edit-sessions");
    let mut session = Session::create(sessions.path(), "s").unwrap();
    let edit = |id, old: &str, new: &str| {
        let args = json!({ "path": "a.txt", "old_text": old, "new_text": new }).to_string();
        calls_reply(&[(id, "edit_file", args.as_str())])
    };
    let model = ScriptedModel::from_replies(vec![
        check_reply("1"),
        check_reply("2"),
        edit("3", "broken", "still wrong"),
        check_reply("4"),
        check_reply("5"),
        check_reply("6"),
        edit("7", "still wrong", "fixed"),
        check_reply("8"),
        final_reply(),
    ]);

    let result = run_script(&harness, &mut session, &model);

    let notice = "This exact call already failed the same way";
    let results = tool_results(&session);
    assert_eq!(results[3].1, "1 test failed", "the first check after the edit starts a new count");
    assert!(results[4].1.starts_with("1 test failed\n") && results[4].1.contains(notice));
    assert!(results[5].1.starts_with(notice), "nothing changed since step 5: {}", results[5].1);
    assert_eq!((results[7].1.as_str(), results[7].2), ("exit status: 0\nall good", false));
    assert_eq!(runs.load(Ordering::SeqCst), 5);
    assert_eq!(result.repeated_failures, 3);
}

#[test]
fn a_failed_check_runs_again_when_its_report_was_shortened() {
    let tmp = TempDir::new("recheck-after-cut");
    let runs = Arc::new(AtomicUsize::new(0));
    let mut harness = small_window_harness(&tmp);
    let report = long_text("report");
    harness.register_tool(Box::new(CheckFileTool { runs: Arc::clone(&runs), report: report.clone() }));
    let sessions = TempDir::new("recheck-after-cut-sessions");
    let mut session = Session::create(sessions.path(), "s").unwrap();
    let model = ScriptedModel::from_replies(vec![
        check_reply("1"),
        check_reply("2"),
        calls_reply(&[("3", "read_file", r#"{"path":"b.txt"}"#)]),
        calls_reply(&[("4", "read_file", r#"{"path":"c.txt"}"#)]),
        check_reply("5"),
        check_reply("6"),
        final_reply(),
    ]);

    run_script(&harness, &mut session, &model);

    assert!(!request_shows(&model.seen_requests()[4].0, &report), "the report was not shortened");
    let results = tool_results(&session);
    assert!(results[4].1.starts_with(&report), "step 5 got: {}", results[4].1);
    assert!(results[5].1.starts_with("This exact call already failed"), "step 6 got: {}", results[5].1);
    assert_eq!(runs.load(Ordering::SeqCst), 3);
}

// ---------------------------------------------------------------------------
// Failed output keeps its start and its end
// ---------------------------------------------------------------------------

#[test]
fn a_failed_command_shows_its_reason_at_the_end() {
    let long_report = format!("exit status: 1\n{}assertion failed: 3 != 4", long_text("report"));
    let huge_report = format!(
        "exit status: 1\n{}assertion failed: 3 != 4",
        (0..20).map(|n| long_text(&format!("part-{n}-ü"))).collect::<String>()
    );
    for (report, whole) in [(long_report, true), (huge_report, false)] {
        let tmp = TempDir::new("failed-output");
        std::fs::write(tmp.path().join("a.txt"), "broken\n").unwrap();
        let mut harness = Harness::new(Workspace::new(tmp.path()).unwrap(), HarnessConfig::default());
        harness.register_tool(Box::new(CheckFileTool { runs: Arc::default(), report: report.clone() }));
        let sessions = TempDir::new("failed-output-sessions");
        let mut session = Session::create(sessions.path(), "s").unwrap();

        run_script(&harness, &mut session, &ScriptedModel::from_replies(vec![check_reply("1"), final_reply()]));

        let shown = &tool_results(&session)[0].1;
        assert!(shown.starts_with("exit status: 1\nfile "), "{shown}");
        assert!(shown.ends_with("\nassertion failed: 3 != 4"), "{shown}");
        assert_eq!(*shown == report, whole);
        if !whole {
            let (start, end) = shown.split_once("[eva: ").expect("a line that says what is missing");
            let (note, end) = end.split_once(" bytes) left out here]\n").unwrap();
            let missing = note.split_once(" lines (").unwrap().1;
            assert!(end.len() > start.len(), "the end is the larger part");
            assert_eq!(start.len() + end.len() + missing.parse::<usize>().unwrap(), report.len());
            assert!(shown.len() <= 11 * 1024, "{} bytes", shown.len());
        }
    }
}

// ---------------------------------------------------------------------------
// Every call has a result, also when the turn was stopped
// ---------------------------------------------------------------------------

/// A person presses Stop while this tool runs.
struct StoppedTool {
    stop: Arc<AtomicBool>,
}

impl Tool for StoppedTool {
    fn name(&self) -> &str {
        "slow_step"
    }

    fn description(&self) -> &str {
        "Test tool during which the turn is stopped."
    }

    fn parameters_schema(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn run(&self, _args: Value, _ctx: &ToolContext<'_>) -> ToolOutput {
        self.stop.store(true, Ordering::SeqCst);
        ToolOutput::ok("half done", "half done")
    }
}

#[test]
fn stopping_a_turn_answers_the_calls_that_did_not_run() {
    let tmp = TempDir::new("stopped-calls");
    let stop = Arc::new(AtomicBool::new(false));
    let mut harness = Harness::new(Workspace::new(tmp.path()).unwrap(), HarnessConfig::default());
    harness.register_tool(Box::new(StoppedTool { stop: Arc::clone(&stop) }));
    let sessions = TempDir::new("stopped-calls-sessions");
    let calls = calls_reply(&[("1", "slow_step", "{}"), ("2", "list_dir", "{}"), ("3", "slow_step", "{}")]);
    let not_run = |name: &str| (name.to_string(), "Not run: the turn was stopped.".to_string(), true);

    // Stopped while the first of three calls runs.
    let mut session = Session::create(sessions.path(), "during").unwrap();
    let model = ScriptedModel::from_replies(vec![calls.clone()]);
    let mut gate = ApprovalGate::allow_all();
    let result = harness.run_turn(&model, &mut session, "Go", &mut gate, &stop, &mut |_| {}).unwrap();
    assert_eq!(result.stop_reason, StopReason::Cancelled);
    assert_eq!(
        tool_results(&session),
        [("slow_step".into(), "half done".into(), false), not_run("list_dir"), not_run("slow_step")]
    );

    // Stopped after the reply came in and before its first call.
    stop.store(false, Ordering::SeqCst);
    let mut session = Session::create(sessions.path(), "before").unwrap();
    let text_then_calls = ScriptStep::ReplyWithStream {
        reply: calls,
        text_chunks: vec!["Looking.".into()],
        thinking_chunks: Vec::new(),
    };
    let model = ScriptedModel::from_steps(vec![text_then_calls]);
    let mut gate = ApprovalGate::allow_all();
    harness
        .run_turn(&model, &mut session, "Go", &mut gate, &stop, &mut |event| {
            if matches!(event, HarnessEvent::TextDelta { .. }) {
                stop.store(true, Ordering::SeqCst);
            }
        })
        .unwrap();
    assert_eq!(tool_results(&session), [not_run("slow_step"), not_run("list_dir"), not_run("slow_step")]);
}

#[test]
fn a_saved_session_with_unanswered_calls_works_again() {
    let tmp = TempDir::new("open-calls");
    let harness = Harness::new(Workspace::new(tmp.path()).unwrap(), HarnessConfig::default());
    let sessions = TempDir::new("open-calls-sessions");
    let mut session = Session::create(sessions.path(), "s").unwrap();
    // This server names the first call of every reply "call_0".
    let healthy = calls_reply(&[("call_0", "list_dir", "{}")]).into_message();
    let broken = calls_reply(&[("call_0", "read_file", "{}"), ("call_1", "list_dir", "{}")]).into_message();
    let saved = [
        Message::user("First"),
        healthy.clone(),
        Message::tool_result("call_0", "list_dir", "(empty)", false),
        broken.clone(),
        Message::tool_result("call_1", "list_dir", "(empty)", false),
        Message::user("Second"),
        healthy,
    ];
    for message in &saved {
        session.append_message(message.clone()).unwrap();
    }
    let mut session = Session::load(sessions.path(), "s").unwrap();
    let model = ScriptedModel::from_replies(vec![final_reply()]);

    run_script(&harness, &mut session, &model);

    let unknown = |id: &str, name: &str| {
        Message::tool_result(
            id,
            name,
            "No result was saved for this call because the turn ended early. It may have run, so check before you repeat it.",
            true,
        )
    };
    let mut expected = saved.to_vec();
    expected.insert(4, unknown("call_0", "read_file"));
    expected.extend([unknown("call_0", "list_dir"), Message::user("Go")]);
    assert_eq!(model.seen_requests()[0].0, expected);
    assert_eq!(session.messages()[..7], saved, "the saved session stays as it was");
}

#[test]
fn a_session_with_all_results_is_sent_as_it_is() {
    let tmp = TempDir::new("answered-calls");
    let harness = small_window_harness(&tmp);
    let sessions = TempDir::new("answered-calls-sessions");
    let mut session = Session::create(sessions.path(), "s").unwrap();
    let model = ScriptedModel::from_replies(vec![
        calls_reply(&[("1", "list_dir", "{}"), ("1", "list_dir", "{}")]),
        final_reply(),
    ]);
    run_script(&harness, &mut session, &model);
    assert_eq!(harness.model_view(&session), session.messages());
}

// ---------------------------------------------------------------------------
// A tool name that does not exist
// ---------------------------------------------------------------------------

fn answers_to_unknown_tools(config: HarnessConfig, extra: usize, names: &[&str]) -> Vec<String> {
    let tmp = TempDir::new("unknown-tool");
    let mut harness = Harness::new(Workspace::new(tmp.path()).unwrap(), config);
    for n in 0..extra {
        harness.register_tool(Box::new(CustomSecretTool { name: format!("lookup_number_{n:02}") }));
    }
    let sessions = TempDir::new("unknown-tool-sessions");
    let mut session = Session::create(sessions.path(), "s").unwrap();
    let args = r#"{"command":"touch made.txt","program":"touch","args":["made.txt"]}"#;
    let mut replies: Vec<ModelReply> = names.iter().map(|name| calls_reply(&[("1", name, args)])).collect();
    replies.push(final_reply());
    let result = run_script(&harness, &mut session, &ScriptedModel::from_replies(replies));
    assert_eq!(result.teaching_refusals, names.len());
    assert!(!tmp.path().join("made.txt").exists(), "a guessed tool must never run");
    tool_results(&session).into_iter().map(|(_, text, is_error)| {
        assert!(is_error);
        text
    }).collect()
}

#[test]
fn an_unknown_tool_is_answered_with_the_right_name_and_the_list() {
    let all = "read_file, write_file, edit_file, list_dir, search_files, run_command";
    let answers = answers_to_unknown_tools(
        HarnessConfig::default(),
        0,
        &["bash", "Grep", "default_api.read_file", "ReadFile", "make_coffee"],
    );
    assert_eq!(answers[0], format!("Unknown tool 'bash'. Use run_command instead. Your tools: {all}."));
    assert_eq!(answers[1], format!("Unknown tool 'Grep'. Use search_files instead. Your tools: {all}."));
    for (answer, asked) in answers[2..4].iter().zip(["default_api.read_file", "ReadFile"]) {
        assert_eq!(*answer, format!("Unknown tool '{asked}'. Use read_file instead. Your tools: {all}."));
    }
    assert_eq!(answers[4], format!("Unknown tool 'make_coffee'. Your tools: {all}."));
}

#[test]
fn a_long_tool_list_is_cut_between_names_and_says_how_many_are_missing() {
    let answer = answers_to_unknown_tools(HarnessConfig::default(), 60, &["shell"]).remove(0);
    assert!(answer.starts_with("Unknown tool 'shell'. Use run_command instead. Your tools: read_file, "), "{answer}");
    assert!(answer.chars().count().div_ceil(4) <= teaching_result_token_budget(8_192), "{answer}");
    let (names, more) = answer.split_once(" (+").expect("a count of the names left out");
    let shown = names.split_once("Your tools: ").unwrap().1.split(", ").count();
    assert_eq!(more, format!("{} more).", 66 - shown));
}

#[test]
fn an_unknown_tool_whose_match_is_not_loaded_says_how_to_load_it() {
    let config = HarnessConfig {
        context_budget: ContextBudget::new(8_000, 1_024, 0.80),
        hide_tools_when_small: true,
        ..HarnessConfig::default()
    }
    .with_builtin_instructions();
    let answer = answers_to_unknown_tools(config, 0, &["bash"]).remove(0);
    assert!(
        answer.starts_with(
            "Unknown tool 'bash'. Use run_command instead; call load_tools with {\"names\": [\"run_command\"]} first. Your tools: "
        ),
        "{answer}"
    );
}

/// Writes to `a.txt` and then ends with an error, like `sed … && test` whose test fails.
struct ChangeThenFailTool;

impl Tool for ChangeThenFailTool {
    fn name(&self) -> &str {
        "change_then_fail"
    }

    fn description(&self) -> &str {
        "Test tool that changes a.txt and fails."
    }

    fn parameters_schema(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Command
    }

    fn run(&self, _args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        std::fs::write(ctx.workspace.root().join("a.txt"), "fixed\n").unwrap();
        ToolOutput::err("exit status: 1")
    }
}

#[test]
fn a_failed_check_runs_again_after_another_command_changed_files_and_failed() {
    let tmp = TempDir::new("recheck-after-failed-change");
    std::fs::write(tmp.path().join("a.txt"), "broken\n").unwrap();
    let runs = Arc::new(AtomicUsize::new(0));
    let mut harness = Harness::new(Workspace::new(tmp.path()).unwrap(), HarnessConfig::default());
    harness.register_tool(Box::new(CheckFileTool { runs: Arc::clone(&runs), report: "1 test failed".into() }));
    harness.register_tool(Box::new(ChangeThenFailTool));
    let sessions = TempDir::new("recheck-after-failed-change-sessions");
    let mut session = Session::create(sessions.path(), "s").unwrap();
    let model = ScriptedModel::from_replies(vec![
        check_reply("1"),
        check_reply("2"),
        check_reply("3"),
        calls_reply(&[("4", "change_then_fail", "{}")]),
        check_reply("5"),
        final_reply(),
    ]);

    run_script(&harness, &mut session, &model);

    let results = tool_results(&session);
    assert!(results[2].1.starts_with("This exact call already failed"), "step 3 got: {}", results[2].1);
    assert_eq!((results[4].1.as_str(), results[4].2), ("exit status: 0\nall good", false));
    assert_eq!(runs.load(Ordering::SeqCst), 3);
}

#[test]
fn a_listing_that_lost_its_last_file_is_not_called_unchanged() {
    let tmp = TempDir::new("listing-lost-file");
    for name in ["a.txt", "b.txt"] {
        std::fs::write(tmp.path().join(name), "x\n").unwrap();
    }
    let harness = Harness::new(Workspace::new(tmp.path()).unwrap(), HarnessConfig::default());
    let sessions = TempDir::new("listing-lost-file-sessions");
    let mut session = Session::create(sessions.path(), "s").unwrap();
    let list = |id| calls_reply(&[(id, "list_dir", "{}")]);
    let model = ScriptedModel::from_replies(vec![list("1"), list("2"), final_reply()]);
    let cancel = AtomicBool::new(false);
    harness
        .run_turn(&model, &mut session, "Go", &mut ApprovalGate::allow_all(), &cancel, &mut |event| {
            // Somebody else removes a file between the two listings.
            if matches!(event, HarnessEvent::ToolFinished { tool_call_id, .. } if tool_call_id == "1") {
                std::fs::remove_file(tmp.path().join("b.txt")).unwrap();
            }
        })
        .unwrap();

    let second = &tool_results(&session)[1].1;
    assert!(second.contains("a.txt") && !second.contains("b.txt"), "{second}");
    assert!(!second.contains("unchanged"), "{second}");
}

#[test]
fn a_program_that_could_not_start_does_not_count_as_a_change() {
    let tmp = TempDir::new("missing-programs");
    let harness = Harness::new(Workspace::new(tmp.path()).unwrap(), HarnessConfig::default());
    let sessions = TempDir::new("missing-programs-sessions");
    let mut session = Session::create(sessions.path(), "s").unwrap();
    let start = |id, program: &str| {
        calls_reply(&[(id, "run_command", json!({ "program": program }).to_string().as_str())])
    };
    // A small model that goes back and forth between two programs that are not there.
    let (a, b) = ("no-such-program-a", "no-such-program-b");
    let mut replies: Vec<ModelReply> = [("1", a), ("2", b), ("3", a), ("4", b), ("5", a), ("6", b)]
        .map(|(id, program)| start(id, program))
        .into();
    replies.push(final_reply());

    let result = run_script(&harness, &mut session, &ScriptedModel::from_replies(replies));

    let notice = "This exact call already failed the same way";
    let results = tool_results(&session);
    assert!(results[2].1.contains(a) && results[2].1.contains(notice), "{}", results[2].1);
    assert!(results[4].1.starts_with(notice) && results[5].1.starts_with(notice), "{results:?}");
    assert_eq!(result.repeated_failures, 4);
}

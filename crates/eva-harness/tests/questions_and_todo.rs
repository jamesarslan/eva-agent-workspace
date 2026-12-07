//! Tests for multi-question batches, `ask_user`, `update_todo`, and new `HarnessEvent` variants.

use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use eva_harness::{
    normalize_html_form_questions, normalize_structured_questions, ApprovalGate,
    AutoDeclineQuestionGate, FinishReason, FnQuestionGate, Harness, HarnessConfig, HarnessError,
    HarnessEvent, Message, Model, ModelReply, QuestionAnswer, QuestionBatch,
    QuestionBatchResponse, Session, StopReason, TodoItem, TodoStatus, ToolCall, ToolSpec,
    UpdateTodoTool, Workspace, ASK_USER_NAME, UPDATE_TODO_NAME,
};
use serde_json::json;

struct ScriptedModel {
    replies: Mutex<VecDeque<ModelReply>>,
    seen_tools: Mutex<Vec<Vec<String>>>,
}

impl ScriptedModel {
    fn new(replies: Vec<ModelReply>) -> Self {
        Self {
            replies: Mutex::new(VecDeque::from(replies)),
            seen_tools: Mutex::new(Vec::new()),
        }
    }

    fn seen_tool_names(&self) -> Vec<Vec<String>> {
        self.seen_tools.lock().unwrap().clone()
    }
}

impl Model for ScriptedModel {
    fn complete(
        &self,
        _messages: &[Message],
        tools: &[ToolSpec],
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        self.seen_tools
            .lock()
            .unwrap()
            .push(tools.iter().map(|t| t.name.clone()).collect());
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted reply");
        if !reply.content.is_empty() {
            on_text(&reply.content);
        }
        Ok(reply)
    }
}

fn scratch_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "eva-harness-qt-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn harness_ask_user_emits_pending_and_answered_events() {
    let dir = scratch_dir("ask");
    let ws = Workspace::new(&dir).unwrap();
    let mut session = Session::create(&dir, "s1").unwrap();

    let gate = Arc::new(FnQuestionGate::new(|batch: QuestionBatch| {
        assert_eq!(batch.questions.len(), 2);
        Ok(QuestionBatchResponse {
            batch_id: batch.id,
            cancelled: false,
            answers: vec![
                QuestionAnswer {
                    question_id: "delivery".into(),
                    selected: vec!["pr".into()],
                    custom_text: None,
                },
                QuestionAnswer {
                    question_id: "checks".into(),
                    selected: vec!["unit".into(), "lint".into()],
                    custom_text: Some("skip slow benchmarks".into()),
                },
            ],
        })
    }));

    let harness = Harness::new(ws, HarnessConfig::default()).with_question_gate(gate);
    assert!(
        harness.tool_specs().iter().any(|s| s.name == ASK_USER_NAME),
        "ask_user should be registered when a QuestionGate is attached"
    );

    let model = ScriptedModel::new(vec![
        ModelReply {
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ToolCall {
                id: "tc_ask".into(),
                name: ASK_USER_NAME.into(),
                arguments: json!({
                    "title": "Plan confirmation",
                    "questions": [
                        {
                            "id": "delivery",
                            "header": "Delivery",
                            "prompt": "How should we deliver this?",
                            "options": [
                                { "id": "pr", "label": "Pull request", "recommended": true },
                                { "id": "branch", "label": "Branch only" }
                            ]
                        },
                        {
                            "id": "checks",
                            "header": "Checks",
                            "prompt": "Which checks?",
                            "multi_select": true,
                            "options": [
                                { "id": "unit", "label": "Unit tests" },
                                { "id": "lint", "label": "Lint" }
                            ]
                        }
                    ]
                })
                .to_string(),
                provider_data: None,
            }],
            finish_reason: FinishReason::ToolCalls,
            usage: None,
            provider_data: None,
        },
        ModelReply {
            content: "Proceeding with PR delivery and unit + lint checks.".into(),
            reasoning: None,
            tool_calls: vec![],
            finish_reason: FinishReason::Stop,
            usage: None,
            provider_data: None,
        },
    ]);

    let mut approval = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();
    let turn = harness
        .run_turn(
            &model,
            &mut session,
            "Help plan this change",
            &mut approval,
            &cancel,
            &mut |ev| events.push(ev.clone()),
        )
        .unwrap();

    assert_eq!(turn.stop_reason, StopReason::Completed);
    assert!(turn.answer.contains("PR delivery"));
    assert!(model.seen_tool_names()[0].contains(&ASK_USER_NAME.to_string()));

    let pending = events.iter().find_map(|e| match e {
        HarnessEvent::QuestionsPending { batch } => Some(batch),
        _ => None,
    });
    let answered = events.iter().find_map(|e| match e {
        HarnessEvent::QuestionsAnswered { response } => Some(response),
        _ => None,
    });
    let pending = pending.expect("QuestionsPending event");
    let answered = answered.expect("QuestionsAnswered event");
    assert_eq!(pending.id, answered.batch_id);
    assert_eq!(answered.answers.len(), 2);
    assert!(!answered.cancelled);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn harness_auto_decline_question_gate_fails_tool_cleanly() {
    let dir = scratch_dir("decline");
    let ws = Workspace::new(&dir).unwrap();
    let mut session = Session::create(&dir, "s1").unwrap();

    let harness = Harness::new(ws, HarnessConfig::default())
        .with_question_gate(Arc::new(AutoDeclineQuestionGate::default()));

    let model = ScriptedModel::new(vec![
        ModelReply {
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ToolCall {
                id: "tc_ask".into(),
                name: ASK_USER_NAME.into(),
                arguments: json!({
                    "questions": [{ "id": "q1", "prompt": "Proceed?" }]
                })
                .to_string(),
                provider_data: None,
            }],
            finish_reason: FinishReason::ToolCalls,
            usage: None,
            provider_data: None,
        },
        ModelReply {
            content: "Continuing with safe defaults.".into(),
            reasoning: None,
            tool_calls: vec![],
            finish_reason: FinishReason::Stop,
            usage: None,
            provider_data: None,
        },
    ]);

    let mut approval = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();
    let turn = harness
        .run_turn(
            &model,
            &mut session,
            "Run headless",
            &mut approval,
            &cancel,
            &mut |ev| events.push(ev.clone()),
        )
        .unwrap();

    assert_eq!(turn.stop_reason, StopReason::Completed);
    assert!(events
        .iter()
        .any(|e| matches!(e, HarnessEvent::ToolFinished { name, ok: false, .. } if name == ASK_USER_NAME)));
    assert!(!events
        .iter()
        .any(|e| matches!(e, HarnessEvent::QuestionsAnswered { .. })));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn harness_update_todo_emits_todo_updated_in_builtin_and_registered_modes() {
    for builtin_mode in [true, false] {
        let dir = scratch_dir(if builtin_mode { "todo-builtin" } else { "todo-reg" });
        let ws = Workspace::new(&dir).unwrap();
        let mut session = Session::create(&dir, "s1").unwrap();

        let harness = if builtin_mode {
            Harness::new(ws, HarnessConfig::default()).with_todo_tool()
        } else {
            Harness::with_tools(
                ws,
                vec![Box::new(UpdateTodoTool::new())],
                HarnessConfig::default(),
            )
        };
        assert!(harness
            .tool_specs()
            .iter()
            .any(|s| s.name == UPDATE_TODO_NAME));

        let model = ScriptedModel::new(vec![
            ModelReply {
                content: String::new(),
                reasoning: None,
                tool_calls: vec![ToolCall {
                    id: "tc_todo".into(),
                    name: UPDATE_TODO_NAME.into(),
                    arguments: json!({
                        "items": [
                            { "id": "1", "title": "Inspect code", "status": "done" },
                            { "id": "2", "title": "Write tests", "status": "in_progress" }
                        ]
                    })
                    .to_string(),
                    provider_data: None,
                }],
                finish_reason: FinishReason::ToolCalls,
                usage: None,
                provider_data: None,
            },
            ModelReply {
                content: "Checklist updated.".into(),
                reasoning: None,
                tool_calls: vec![],
                finish_reason: FinishReason::Stop,
                usage: None,
                provider_data: None,
            },
        ]);

        let mut approval = ApprovalGate::allow_all();
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        harness
            .run_turn(
                &model,
                &mut session,
                "Track steps",
                &mut approval,
                &cancel,
                &mut |ev| events.push(ev.clone()),
            )
            .unwrap();

        let todo_ev = events.iter().find_map(|e| match e {
            HarnessEvent::TodoUpdated { items } => Some(items),
            _ => None,
        });
        let items = todo_ev.expect("TodoUpdated event");
        assert_eq!(
            items,
            &vec![
                TodoItem {
                    id: "1".into(),
                    title: "Inspect code".into(),
                    status: TodoStatus::Done,
                },
                TodoItem {
                    id: "2".into(),
                    title: "Write tests".into(),
                    status: TodoStatus::InProgress,
                },
            ]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn new_harness_events_round_trip_json() {
    let batch = normalize_structured_questions(&json!({
        "id": "b-1",
        "questions": [{ "id": "q1", "question": "Ready?", "options": [{ "label": "Yes" }], "recommended": 0 }]
    }))
    .unwrap();
    let html_batch = normalize_html_form_questions(
        "<form><fieldset><legend>Pick one</legend><label><input type=\"radio\" name=\"c\" value=\"a\" checked>Alpha</label></fieldset></form>",
        Some("Choice"),
    )
    .unwrap();
    assert_eq!(html_batch.questions[0].options[0].id, "a");

    let events = vec![
        HarnessEvent::QuestionsPending { batch },
        HarnessEvent::QuestionsAnswered {
            response: QuestionBatchResponse {
                batch_id: "b-1".into(),
                cancelled: false,
                answers: vec![QuestionAnswer {
                    question_id: "q1".into(),
                    selected: vec!["Yes".into()],
                    custom_text: None,
                }],
            },
        },
        HarnessEvent::TodoUpdated {
            items: vec![TodoItem {
                id: "1".into(),
                title: "Ship it".into(),
                status: TodoStatus::Done,
            }],
        },
    ];

    for ev in events {
        let raw = serde_json::to_string(&ev).unwrap();
        let back: HarnessEvent = serde_json::from_str(&raw).unwrap();
        assert_eq!(back, ev);
    }
}

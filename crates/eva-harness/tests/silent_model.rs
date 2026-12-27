//! What a turn does while its model is silent, and when a call broke off without a word.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use eva_harness::{
    ApprovalGate, FinishReason, Harness, HarnessConfig, HarnessError, HarnessEvent, HarnessTuning, Message, Model, ModelReply, Session, ToolCall,
    ToolSpec, Workspace,
};
use serde_json::json;

/// What the model does in one call: its thoughts come before the end.
type Play = (&'static str, Result<ModelReply, HarnessError>);

struct Script {
    plays: Mutex<VecDeque<Play>>,
    asked: Mutex<Vec<Vec<Message>>>,
}

impl Script {
    fn new(plays: Vec<Play>) -> Self {
        Self { plays: Mutex::new(plays.into()), asked: Mutex::default() }
    }

    fn asked(&self) -> Vec<Vec<Message>> {
        self.asked.lock().unwrap().clone()
    }
}

impl Model for Script {
    fn complete(&self, _: &[Message], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        unreachable!("the harness streams")
    }

    fn complete_stream(
        &self,
        messages: &[Message],
        _: &[ToolSpec],
        _: &AtomicBool,
        _: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        self.asked.lock().unwrap().push(messages.to_vec());
        let (thoughts, end) = self.plays.lock().unwrap().pop_front().expect("no more calls are expected");
        on_thinking(thoughts);
        end
    }
}

fn says(text: &str) -> ModelReply {
    ModelReply { content: text.into(), reasoning: None, tool_calls: Vec::new(), finish_reason: FinishReason::Stop, usage: None, provider_data: None }
}

fn writes(path: &str) -> ModelReply {
    let arguments = json!({"path": path, "content": "one\n"}).to_string();
    let call = ToolCall { id: "call_1".into(), name: "write_file".into(), arguments, provider_data: None };
    ModelReply { tool_calls: vec![call], finish_reason: FinishReason::ToolCalls, ..says("") }
}

fn silent() -> HarnessError {
    HarnessError::ModelTransient { message: "the model server was reached but sent nothing at all for 3 minutes, so the request timed out".into() }
}

/// Runs one turn: how it ended, and the events of the retries.
fn turn(script: &Script, another_model_waits: bool) -> (Result<String, HarnessError>, Vec<HarnessEvent>) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let folder = std::env::temp_dir().join(format!("eva-silent-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(folder.join("work")).unwrap();
    let tuning = HarnessTuning { keep_going: true, ..HarnessTuning::default() };
    let config = HarnessConfig { retry_base_delay: Duration::from_millis(1), another_model_waits, tuning, ..HarnessConfig::default() };
    let harness = Harness::new(Workspace::new(folder.join("work")).unwrap(), config);
    let mut session = Session::create(folder.join("sessions"), "silent").unwrap();
    let mut events = Vec::new();
    let ended = harness.run_turn(script, &mut session, "Go", &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |event| {
        if matches!(event, HarnessEvent::ModelRetrying { .. }) {
            events.push(event.clone());
        }
    });
    let _ = std::fs::remove_dir_all(&folder);
    (ended.map(|turn| turn.answer), events)
}

fn waits(events: &[HarnessEvent]) -> Vec<(usize, usize, u64)> {
    events
        .iter()
        .map(|event| match event {
            HarnessEvent::ModelRetrying { attempt, max_attempts, delay_ms, .. } => (*attempt, *max_attempts, *delay_ms),
            other => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn a_silent_call_gets_one_retry_and_the_work_stays() {
    let script = Script::new(vec![("", Ok(writes("a.txt"))), ("", Err(silent())), ("", Ok(says("Done.")))]);
    let (ended, retries) = turn(&script, false);
    assert_eq!(ended.unwrap(), "Done.");
    assert_eq!(waits(&retries), [(1, 1, 1)]);
    let HarnessEvent::ModelRetrying { message, .. } = &retries[0] else { panic!() };
    assert_eq!(message, "The model sent nothing for too long. Trying again, 1 of 1.");
    let asked = script.asked();
    assert!(asked[1].len() > asked[0].len() && asked[1..].iter().all(|request| *request == asked[1]), "the file is written once");

    let always = Script::new((0..2).map(|_| ("", Err(silent()))).collect());
    let (ended, retries) = turn(&always, false);
    assert!(ended.unwrap_err().to_string().contains("was reached but sent nothing"));
    assert_eq!(retries.len(), 1);
}

#[test]
fn another_model_answers_sooner_than_a_silent_one_but_only_before_the_work_began() {
    let script = Script::new(vec![("", Err(silent()))]);
    let (ended, retries) = turn(&script, true);
    assert!(ended.is_err() && retries.is_empty());
    // Work that began stays with its model, so nobody else can go on.
    let script = Script::new(vec![("", Ok(writes("a.txt"))), ("", Err(silent())), ("", Ok(says("Done.")))]);
    assert_eq!(turn(&script, true).0.unwrap(), "Done.");
}

#[test]
fn thoughts_alone_do_not_stand_in_the_way_of_another_try() {
    let refused = |status| HarnessError::ModelHttp { status, body: String::new() };
    let cut = HarnessError::ModelCut("the model server began to reply and then sent nothing for 5 minutes, so the request timed out".into());
    for broken in [silent(), cut, refused(503), HarnessError::ModelCut("The reply ended before it was complete.".into())] {
        let what = broken.to_string();
        let script = Script::new(vec![("Let me see.", Err(broken)), ("Let me see.", Ok(says("Done.")))]);
        assert_eq!(turn(&script, false).0.unwrap(), "Done.", "{what}");
    }
}

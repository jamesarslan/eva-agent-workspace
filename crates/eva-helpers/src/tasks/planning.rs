//! A bounded planner gets one tool-free request to turn observed code into a plan.
use eva_harness::{HarnessError, Message, Model, ModelReply, ToolSpec};
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Context compaction and a retry after an empty reply can use more than
/// one model request in a single step. They share the planner's reservation.
pub(super) struct Bounded<'a> {
    inner: &'a dyn Model,
    remaining: AtomicUsize,
}

impl<'a> Bounded<'a> {
    pub(super) fn new(inner: &'a dyn Model, requests: usize) -> Self {
        Self {
            inner,
            remaining: AtomicUsize::new(requests),
        }
    }

    fn reserve(&self) -> Result<(), HarnessError> {
        self.remaining
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .map(|_| ())
            .map_err(|_| HarnessError::Model("The planner used its reserved requests.".into()))
    }
}

impl Model for Bounded<'_> {
    fn complete(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        self.reserve()?;
        self.inner.complete(messages, tools, on_text)
    }

    fn complete_stream(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        self.reserve()?;
        self.inner
            .complete_stream(messages, tools, cancel, on_text, on_thinking)
    }
}

pub(super) const SYNTHESIZE: &str = "\
Write the implementation plan now using only the file contents and matches already returned. \
No more tools are available. Return one short JSON object with five string fields. \
Use file for the exact relative path you inspected, symbol for one existing identifier in that file, \
change for the specific edit and edge case to handle, verify for a targeted test name or command, \
and expect for its observable expected result. Never claim tests ran. If evidence is insufficient, \
give partial findings in plain text and say what the implementer should inspect.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    file: String,
    symbol: String,
    change: String,
    verify: String,
    expect: String,
}

/// Check the reported location against successful tool results, never a path
/// mentioned in the task or a skipped tool call. This is a minimum evidence
/// check. The implementer still needs to verify the proposed change and test.
pub(super) fn grounded(messages: &[Message], text: &str) -> bool {
    let text = text
        .strip_prefix("```json")
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(text);
    let Ok(plan) = serde_json::from_str::<Plan>(text) else {
        return false;
    };
    // A one-word status such as "done" or "passed" is not a description.
    let describes = |s: &str| {
        s.split_whitespace()
            .filter(|w| w.chars().any(char::is_alphanumeric))
            .nth(1)
            .is_some()
    };
    if plan.file.trim().is_empty()
        || !plan.symbol.chars().any(char::is_alphabetic)
        || !describes(&plan.change)
        || !plan.verify.chars().any(char::is_alphanumeric)
        || !describes(&plan.expect)
    {
        return false;
    }

    let path = plan.file.trim_start_matches("./");
    let matches_symbol = |code: &str| {
        code.split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|word| word == plan.symbol)
    };
    let mut calls = &[][..];
    for message in messages {
        match message {
            Message::Assistant { tool_calls, .. } => calls = tool_calls,
            Message::Tool {
                name,
                is_error: false,
                tool_call_id,
                content,
                ..
            } if name == "read_file" => {
                let observed = calls
                    .iter()
                    .find(|c| c.name == *name && c.id == *tool_call_id)
                    .and_then(|c| serde_json::from_str::<serde_json::Value>(&c.arguments).ok());
                if observed
                    .as_ref()
                    .and_then(|args| args["path"].as_str())
                    .is_some_and(|p| p.trim_start_matches("./") == path)
                    && matches_symbol(content.as_str())
                {
                    return true;
                }
            }
            Message::Tool {
                name,
                is_error: false,
                content,
                ..
            } if name == "search_files" => {
                // Match the exact path and symbol on the same path:line: source row.
                if content.as_str().lines().any(|row| {
                    row.strip_prefix(path)
                        .and_then(|s| s.strip_prefix(':'))
                        .and_then(|s| s.split_once(": "))
                        .is_some_and(|(line, code)| {
                            line.parse::<usize>().is_ok() && matches_symbol(code)
                        })
                }) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_harness::{
        FinishReason, Harness, HarnessConfig, HarnessError, Model, ModelReply, Session, StopReason,
        ToolCall, ToolSpec, Workspace,
    };
    use eva_turns::{tools_for_role, ToolRole};
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn plan() -> String {
        json!({
            "file": "src/lib.rs", "symbol": "load_notes",
            "change": "Ignore blank rows in load_notes before decoding each row.",
            "verify": "cargo test blank_rows", "expect": "A blank row between two notes preserves both notes."
        })
        .to_string()
    }

    #[test]
    fn only_a_file_and_identifier_observed_together_support_a_specific_plan() {
        let report = plan();
        let evidence = [Message::tool_result(
            "a",
            "search_files",
            "src/lib.rs:3: fn load_notes() {}",
            false,
        )];
        assert!(grounded(&evidence, &report));
        assert!(!grounded(
            &evidence,
            "I searched the folder. More work remains."
        ));
        let generic = json!({"file":"src/lib.rs", "symbol":"load_notes", "change":"fix", "verify":"test", "expect":"passed"});
        assert!(!grounded(&evidence, &generic.to_string()));
        for field in ["change", "verify", "expect"] {
            let mut missing: serde_json::Value = serde_json::from_str(&report).unwrap();
            missing[field] = json!("");
            assert!(!grounded(&evidence, &missing.to_string()));
        }
        let wrong = [Message::tool_result(
            "a",
            "search_files",
            "src/lib.rs:3: fn reload_notes() {}\nother.rs:4: fn load_notes() {}",
            false,
        )];
        assert!(!grounded(&wrong, &report));
        let failed = [Message::tool_result(
            "a",
            "search_files",
            "src/lib.rs:3: fn load_notes() {}",
            true,
        )];
        assert!(!grounded(&failed, &report));
    }

    struct Script {
        calls: AtomicUsize,
        batch: bool,
        final_text: String,
        finish: FinishReason,
    }

    impl Model for Script {
        fn complete(
            &self,
            messages: &[Message],
            tools: &[ToolSpec],
            _: &mut dyn FnMut(&str),
        ) -> Result<ModelReply, HarnessError> {
            let read = |id: &str, path: &str| ToolCall {
                id: id.into(),
                name: "read_file".into(),
                provider_data: None,
                arguments: json!({"path": path}).to_string(),
            };
            let mut reply = ModelReply {
                content: String::new(),
                reasoning: None,
                tool_calls: vec![],
                finish_reason: FinishReason::ToolCalls,
                usage: None,
                provider_data: None,
            };
            match self.calls.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    reply.tool_calls.push(read("one", "src/lib.rs"));
                    if self.batch {
                        reply.tool_calls.push(read("two", "src/skipped.rs"));
                    }
                }
                1 => {
                    assert!(tools.is_empty());
                    assert!(messages
                        .iter()
                        .any(|m| matches!(m, Message::User { content, .. } if content.as_str().contains(SYNTHESIZE))));
                    reply.content.clone_from(&self.final_text);
                    reply.finish_reason = self.finish.clone();
                }
                _ => panic!("a second final request would exceed the planner budget"),
            }
            Ok(reply)
        }
    }

    #[test]
    fn retries_and_compaction_cannot_spend_the_primary_reserved_step() {
        let model = Script {
            calls: AtomicUsize::new(0),
            batch: false,
            final_text: plan(),
            finish: FinishReason::Stop,
        };
        let planner = Bounded::new(&model, 1);
        planner
            .complete_stream(&[], &[], &AtomicBool::new(false), &mut |_| {}, &mut |_| {})
            .unwrap();
        assert!(planner.complete(&[], &[], &mut |_| {}).is_err());
        let next =
            planner.complete_stream(&[], &[], &AtomicBool::new(false), &mut |_| {}, &mut |_| {});
        assert!(matches!(next, Err(HarnessError::Model(_))));
        assert_eq!(model.calls.load(Ordering::SeqCst), 1);
    }

    fn synthesize(batch: bool, final_text: String, finish: FinishReason) -> StopReason {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("src/lib.rs"), "fn load_notes() {}").unwrap();
        let mut session = Session::create(root.path(), "plan").unwrap();
        let model = Script {
            calls: AtomicUsize::new(0),
            batch,
            final_text,
            finish,
        };
        let agent = Harness::with_tools(
            Workspace::new(root.path()).unwrap(),
            tools_for_role(ToolRole::ReadOnly),
            HarnessConfig {
                max_steps: if batch { 5 } else { 1 },
                ..Default::default()
            },
        )
        .with_max_tool_calls(Some(1))
        .with_final_report(SYNTHESIZE, grounded);
        let turn = agent
            .run_turn(
                &model,
                &mut session,
                "Support blank rows",
                &mut super::super::default_readonly_gate(root.path()),
                &AtomicBool::new(false),
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(model.calls.load(Ordering::SeqCst), 2);
        turn.stop_reason
    }

    #[test]
    fn both_limits_reserve_one_synthesis_and_reject_skipped_or_unfinished_evidence() {
        for batch in [false, true] {
            assert_eq!(
                synthesize(batch, plan(), FinishReason::Stop),
                StopReason::Completed
            );
            assert_eq!(
                synthesize(batch, plan(), FinishReason::Length),
                StopReason::MaxSteps
            );
            assert_eq!(
                synthesize(batch, plan(), FinishReason::ContentFilter),
                StopReason::MaxSteps
            );
            assert_eq!(
                synthesize(batch, "Still looking".into(), FinishReason::Stop),
                StopReason::MaxSteps
            );
        }
        let skipped = plan().replace("src/lib.rs", "src/skipped.rs");
        assert_eq!(
            synthesize(true, skipped, FinishReason::Stop),
            StopReason::MaxSteps
        );
    }
}

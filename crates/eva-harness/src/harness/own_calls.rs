//! The calls the harness answers itself: questions, the plan, tools on demand and skills.

use serde_json::Value;

use super::teaching::{cap_teaching_result, invalid_json_message, teaching_result_token_budget};
use super::{emit_and_record, Harness};
use crate::approval::{
    denial_message, no_answer_message, rule_refusal_message, ApprovalGate, ApprovalOutcome,
    ApprovalRequest, ToolKind,
};
use crate::error::HarnessError;
use crate::event::HarnessEvent;
use crate::message::Message;
use crate::phrases::{
    invalid_args_finish_phrase, invalid_args_start_phrase, tool_finish_phrase,
    tool_refusal_phrase, tool_start_phrase, RefusalKind,
};
use crate::repair::ReadyCall;
use crate::schema;
use crate::session::Session;
use crate::tool::ToolOutput;
use crate::tools::ask_user::{
    ask_user_schema, ask_user_usage_hint, format_question_response, parse_ask_user_batch,
};
use crate::tools::load_tools::{load_tools_schema, load_tools_usage_hint, summarize_load_tools, LOAD_TOOLS_NAME};
use crate::tools::read_skill::{read_skill_schema, read_skill_usage_hint, summarize_read_skill};
use crate::tools::todo::{
    apply_todo_args, format_todo_output, update_todo_schema, update_todo_usage_hint, TodoItem,
};

impl Harness {
    pub(super) fn run_ask_user_call(
        &self,
        session: &mut Session,
        call: &ReadyCall<'_>,
        window_tokens: usize,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<bool, HarnessError> {
        let Some(gate) = self.question_gate.as_ref() else {
            return Ok(true);
        };
        let schema = ask_user_schema();
        let parsed_args: Value = match serde_json::from_str(&call.arguments) {
            Ok(v) => v,
            Err(e) => {
                let msg = cap_teaching_result(
                    invalid_json_message(
                        &call.name,
                        &e.to_string(),
                        &schema,
                        Some(ask_user_usage_hint()),
                    ),
                    window_tokens,
                );
                record_tool_error(session, on_event, call, &msg)?;
                return Ok(true);
            }
        };

        let call_summary = tool_start_phrase(&call.name, &parsed_args, "");
        emit_and_record(
            session,
            on_event,
            HarnessEvent::ToolStarted {
                tool_call_id: call.id.clone(),
                name: call.name.clone(),
                summary: call_summary,
            },
        )?;

        let batch = match parse_ask_user_batch(&parsed_args) {
            Ok(b) => b,
            Err(err) => {
                let msg = cap_teaching_result(err, window_tokens);
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(invalid_args_finish_phrase(&call.name, &parsed_args)),
                )?;
                return Ok(true);
            }
        };

        emit_and_record(
            session,
            on_event,
            HarnessEvent::QuestionsPending {
                batch: batch.clone(),
            },
        )?;

        match gate.ask_blocking(batch.clone()) {
            Ok(response) => {
                emit_and_record(
                    session,
                    on_event,
                    HarnessEvent::QuestionsAnswered {
                        response: response.clone(),
                    },
                )?;
                let output = format_question_response(&batch, &response);
                record_tool_finished(session, on_event, call, &parsed_args, output, None)?;
                Ok(false)
            }
            Err(err) => {
                let msg = cap_teaching_result(err, window_tokens);
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    None,
                )?;
                Ok(false)
            }
        }
    }

    pub(super) fn run_update_todo_call(
        &self,
        session: &mut Session,
        call: &ReadyCall<'_>,
        todo_state: &mut Vec<TodoItem>,
        window_tokens: usize,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<bool, HarnessError> {
        let schema = update_todo_schema();
        let parsed_args: Value = match serde_json::from_str(&call.arguments) {
            Ok(v) => v,
            Err(e) => {
                let msg = cap_teaching_result(
                    invalid_json_message(
                        &call.name,
                        &e.to_string(),
                        &schema,
                        Some(update_todo_usage_hint()),
                    ),
                    window_tokens,
                );
                record_tool_error(session, on_event, call, &msg)?;
                return Ok(true);
            }
        };

        let call_summary = tool_start_phrase(&call.name, &parsed_args, "");
        emit_and_record(
            session,
            on_event,
            HarnessEvent::ToolStarted {
                tool_call_id: call.id.clone(),
                name: call.name.clone(),
                summary: call_summary,
            },
        )?;

        match apply_todo_args(todo_state, &parsed_args) {
            Ok(items) => {
                emit_and_record(
                    session,
                    on_event,
                    HarnessEvent::TodoUpdated {
                        items: items.clone(),
                    },
                )?;
                let output = format_todo_output(&items);
                record_tool_finished(session, on_event, call, &parsed_args, output, None)?;
                Ok(false)
            }
            Err(err) => {
                let msg = cap_teaching_result(err, window_tokens);
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(invalid_args_finish_phrase(&call.name, &parsed_args)),
                )?;
                Ok(true)
            }
        }
    }

    pub(super) fn run_load_tools_call(
        &self,
        session: &mut Session,
        call: &ReadyCall<'_>,
        approval: &mut ApprovalGate,
        window_tokens: usize,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<bool, HarnessError> {
        let schema = load_tools_schema();
        let parsed_args: Value = match serde_json::from_str(&call.arguments) {
            Ok(v) => v,
            Err(e) => {
                let msg = cap_teaching_result(
                    invalid_json_message(
                        &call.name,
                        &e.to_string(),
                        &schema,
                        Some(load_tools_usage_hint()),
                    ),
                    window_tokens,
                );
                record_tool_error(session, on_event, call, &msg)?;
                return Ok(true);
            }
        };

        let call_summary = tool_start_phrase(&call.name, &parsed_args, "");
        emit_and_record(
            session,
            on_event,
            HarnessEvent::ToolStarted {
                tool_call_id: call.id.clone(),
                name: call.name.clone(),
                summary: call_summary.clone(),
            },
        )?;

        let answer_chars = teaching_result_token_budget(window_tokens) * 4;
        if let Some(refusal) =
            schema::refusal(&call.name, &schema, &parsed_args, Some(load_tools_usage_hint()), answer_chars)
        {
            let msg = cap_teaching_result(refusal, window_tokens);
            record_tool_finished(
                session,
                on_event,
                call,
                &parsed_args,
                ToolOutput::err(msg),
                Some(invalid_args_finish_phrase(&call.name, &parsed_args)),
            )?;
            return Ok(true);
        }

        let req = ApprovalRequest {
            tool_name: call.name.clone(),
            kind: ToolKind::ReadOnly,
            summary: summarize_load_tools(&parsed_args),
            arguments: parsed_args.clone(),
        };
        match approval.check_outcome(&req) {
            ApprovalOutcome::Allow => {}
            ApprovalOutcome::Declined(reason) => {
                let msg = cap_teaching_result(
                    denial_message(&req, reason.as_deref()),
                    window_tokens,
                );
                let summary = tool_refusal_phrase(
                    &call.name,
                    &parsed_args,
                    RefusalKind::Declined(reason.as_deref()),
                );
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(summary),
                )?;
                return Ok(true);
            }
            ApprovalOutcome::NoAnswer(reason) => {
                let msg = cap_teaching_result(
                    no_answer_message(&req, reason.as_deref()),
                    window_tokens,
                );
                let summary = tool_refusal_phrase(
                    &call.name,
                    &parsed_args,
                    RefusalKind::NoAnswer(reason.as_deref()),
                );
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(summary),
                )?;
                return Ok(true);
            }
            ApprovalOutcome::RefusedByRule(reason) => {
                let msg = cap_teaching_result(
                    rule_refusal_message(&req, reason.as_deref()),
                    window_tokens,
                );
                let summary = tool_refusal_phrase(
                    &call.name,
                    &parsed_args,
                    RefusalKind::RefusedByRule(reason.as_deref()),
                );
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(summary),
                )?;
                return Ok(true);
            }
        }

        let names: Vec<String> = parsed_args["names"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let mut newly_loaded = Vec::new();
        let mut already_loaded = Vec::new();
        let mut unknown = Vec::new();

        for name in names {
            if self.is_tool_deferred_and_unloaded(&name, session) && !newly_loaded.contains(&name) {
                newly_loaded.push(name);
            } else if self.has_tool(&name) {
                if !already_loaded.contains(&name) {
                    already_loaded.push(name);
                }
            } else if !unknown.contains(&name) {
                unknown.push(name);
            }
        }

        session.mark_tools_loaded(newly_loaded.clone())?;

        let mut parts = Vec::new();
        if !newly_loaded.is_empty() {
            parts.push(format!(
                "Loaded tools (available from the next step): {}.",
                newly_loaded.join(", ")
            ));
        }
        if !already_loaded.is_empty() {
            parts.push(format!(
                "Already available: {}.",
                already_loaded.join(", ")
            ));
        }
        if !unknown.is_empty() {
            // The caller has a `load_tools` too, which may know the name.
            let elsewhere = if self.find_always_tool(LOAD_TOOLS_NAME).is_some() { " An app needs a call of its own." } else { "" };
            parts.push(format!("Unknown tools: {}.{elsewhere}", unknown.join(", ")));
        }
        if parts.is_empty() {
            parts.push("No tool names were requested.".to_string());
        }

        let output = if newly_loaded.is_empty() && already_loaded.is_empty() && !unknown.is_empty()
        {
            ToolOutput::err(cap_teaching_result(parts.join(" "), window_tokens))
        } else {
            let summary = if newly_loaded.is_empty() {
                "no new tools loaded".to_string()
            } else {
                format!("loaded {}", newly_loaded.join(", "))
            };
            ToolOutput::ok(parts.join(" "), summary)
        };
        let is_err = output.is_error;

        record_tool_finished(session, on_event, call, &parsed_args, output, None)?;
        Ok(is_err)
    }

    pub(super) fn run_read_skill_call(
        &self,
        session: &mut Session,
        call: &ReadyCall<'_>,
        approval: &mut ApprovalGate,
        window_tokens: usize,
        effective_output_limit: usize,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<bool, HarnessError> {
        let schema = read_skill_schema();
        let parsed_args: Value = match serde_json::from_str(&call.arguments) {
            Ok(v) => v,
            Err(e) => {
                let msg = cap_teaching_result(
                    invalid_json_message(
                        &call.name,
                        &e.to_string(),
                        &schema,
                        Some(read_skill_usage_hint()),
                    ),
                    window_tokens,
                );
                record_tool_error(session, on_event, call, &msg)?;
                return Ok(true);
            }
        };

        let call_summary = tool_start_phrase(&call.name, &parsed_args, "");
        emit_and_record(
            session,
            on_event,
            HarnessEvent::ToolStarted {
                tool_call_id: call.id.clone(),
                name: call.name.clone(),
                summary: call_summary.clone(),
            },
        )?;

        let answer_chars = teaching_result_token_budget(window_tokens) * 4;
        if let Some(refusal) =
            schema::refusal(&call.name, &schema, &parsed_args, Some(read_skill_usage_hint()), answer_chars)
        {
            let msg = cap_teaching_result(refusal, window_tokens);
            record_tool_finished(
                session,
                on_event,
                call,
                &parsed_args,
                ToolOutput::err(msg),
                Some(invalid_args_finish_phrase(&call.name, &parsed_args)),
            )?;
            return Ok(true);
        }

        let req = ApprovalRequest {
            tool_name: call.name.clone(),
            kind: ToolKind::ReadOnly,
            summary: summarize_read_skill(&parsed_args),
            arguments: parsed_args.clone(),
        };
        match approval.check_outcome(&req) {
            ApprovalOutcome::Allow => {}
            ApprovalOutcome::Declined(reason) => {
                let msg = cap_teaching_result(
                    denial_message(&req, reason.as_deref()),
                    window_tokens,
                );
                let summary = tool_refusal_phrase(
                    &call.name,
                    &parsed_args,
                    RefusalKind::Declined(reason.as_deref()),
                );
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(summary),
                )?;
                return Ok(true);
            }
            ApprovalOutcome::NoAnswer(reason) => {
                let msg = cap_teaching_result(
                    no_answer_message(&req, reason.as_deref()),
                    window_tokens,
                );
                let summary = tool_refusal_phrase(
                    &call.name,
                    &parsed_args,
                    RefusalKind::NoAnswer(reason.as_deref()),
                );
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(summary),
                )?;
                return Ok(true);
            }
            ApprovalOutcome::RefusedByRule(reason) => {
                let msg = cap_teaching_result(
                    rule_refusal_message(&req, reason.as_deref()),
                    window_tokens,
                );
                let summary = tool_refusal_phrase(
                    &call.name,
                    &parsed_args,
                    RefusalKind::RefusedByRule(reason.as_deref()),
                );
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(summary),
                )?;
                return Ok(true);
            }
        }

        let skill_name = parsed_args["name"].as_str().unwrap_or("");
        let rel_path = parsed_args.get("path").and_then(Value::as_str);

        let output = match self
            .skills
            .read_file(skill_name, rel_path, effective_output_limit)
        {
            Ok((content, summary)) => ToolOutput::ok(content, summary),
            Err(msg) => ToolOutput::err(cap_teaching_result(msg, window_tokens)),
        };
        let is_err = output.is_error;

        record_tool_finished(session, on_event, call, &parsed_args, output, None)?;
        Ok(is_err)
    }
}

fn record_tool_error(
    session: &mut Session,
    on_event: &mut dyn FnMut(&HarnessEvent),
    call: &ReadyCall<'_>,
    msg: &str,
) -> Result<(), HarnessError> {
    emit_and_record(
        session,
        on_event,
        HarnessEvent::ToolStarted {
            tool_call_id: call.id.clone(),
            name: call.name.clone(),
            summary: invalid_args_start_phrase(&call.name),
        },
    )?;
    emit_and_record(
        session,
        on_event,
        HarnessEvent::ToolFinished {
            tool_call_id: call.id.clone(),
            name: call.name.clone(),
            ok: false,
            summary: invalid_args_finish_phrase(&call.name, &Value::Null),
            change: None,
            code: None,
        },
    )?;
    session.append_message(Message::tool_result(
        call.id.clone(),
        call.name.clone(),
        msg.to_string(),
        true,
    ))
}

fn record_tool_finished(
    session: &mut Session,
    on_event: &mut dyn FnMut(&HarnessEvent),
    call: &ReadyCall<'_>,
    args: &Value,
    output: ToolOutput,
    summary_override: Option<String>,
) -> Result<(), HarnessError> {
    let summary =
        summary_override.unwrap_or_else(|| tool_finish_phrase(&call.name, args, &output));
    emit_and_record(
        session,
        on_event,
        HarnessEvent::ToolFinished {
            tool_call_id: call.id.clone(),
            name: call.name.clone(),
            ok: !output.is_error,
            summary,
            change: None,
            code: None,
        },
    )?;
    session.append_message(Message::tool_result(
        call.id.clone(),
        call.name.clone(),
        call.with_note(output.content),
        output.is_error,
    ))
}

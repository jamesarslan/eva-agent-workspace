//! One message to one of these agents in Chat, driven by [`eva_programs::run_acp_turn`] through a
//! thin daemon [`TurnHost`] adapter.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use eva_acp::{Form, Offer, Program};
use eva_harness::{QuestionBatch, QuestionItem, QuestionOption};
use eva_programs::{AcpTurnRequest, Agent, SignIn, Step, TurnHost, TurnNotice, TurnUpdate};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::agent_cli_chat::CliInvocationOutcome;
use crate::agent_profiles::host;
use crate::config::EvaConfig;
use crate::db::{ChatMessage, EvaDb, MessageNotice, ToolUsageRecord};
use crate::harness_chat::agents::{Gate, Place};
use crate::harness_chat::{record_tool_usage, DeltaSink};
use crate::questions_api::{QuestionBroker, DEFAULT_QUESTION_WAIT};
use crate::router::Progress;

const RESULTS: usize = 32;
const RESULT: usize = 4_096;

pub(crate) use eva_programs::turn::{left_off, money};

pub(crate) struct Message<'a> {
    pub cfg: &'a EvaConfig,
    pub db: &'a EvaDb,
    pub actor: &'a str,
    pub dot: &'a str,
    pub thread: &'a str,
    pub turn: &'a str,
    pub program: Program,
    pub bin: &'a Path,
    pub folder: &'a Path,
    pub project: Option<&'a str>,
    /// It may read and plan, and change nothing.
    pub only_looks: bool,
    pub model: Option<&'a str>,
    /// The agent's own conversation, and the message without what stands in it already.
    pub goes_on: Option<(&'a str, &'a str)>,
    /// The message with the last ones before it.
    pub prompt: &'a str,
    /// Where a person answers questions with fields. Without one nobody is there.
    pub questions: Option<&'a Arc<QuestionBroker>>,
    pub progress: Progress<'a>,
    pub on_delta: DeltaSink<'a>,
    pub cancel: &'a AtomicBool,
}

struct DaemonHost {
    gate: Gate,
    questions: Option<Arc<QuestionBroker>>,
    dot: String,
    thread: String,
}

impl TurnHost for DaemonHost {
    fn approve(&self, step: &Step, gone: Arc<AtomicBool>) -> (bool, bool) {
        let yes = self.gate.asks(step, gone);
        (yes, yes && self.gate.by_hand(step.tool))
    }

    fn ask_form(
        &self,
        form: &Form,
        program_label: &str,
        gone: Arc<AtomicBool>,
    ) -> Option<Map<String, Value>> {
        let broker = self.questions.as_ref()?;
        let waits = broker.make_gate(
            self.dot.clone(),
            self.thread.clone(),
            gone,
            DEFAULT_QUESTION_WAIT,
        );
        let batch = questions(program_label, form);
        let given = waits.ask_blocking(batch).ok().filter(|g| !g.cancelled)?;
        Some(
            form.answers(
                &given
                    .answers
                    .into_iter()
                    .map(|one| {
                        let own = one.custom_text.filter(|text| !text.trim().is_empty());
                        (
                            one.question_id,
                            own.map_or_else(
                                || {
                                    if one.selected.len() == 1 {
                                        json!(one.selected[0])
                                    } else {
                                        json!(one.selected)
                                    }
                                },
                                |text| json!(text),
                            ),
                        )
                    })
                    .collect(),
            ),
        )
    }

    fn supports_forms(&self) -> bool {
        self.questions.is_some()
    }

    fn note_sign_in(&self, bin: &Path, sign_in: SignIn) {
        let mapped = match sign_in {
            SignIn::Yes => host::SignIn::Yes,
            SignIn::No => host::SignIn::No,
            SignIn::Unclear => host::SignIn::Unclear,
        };
        host::note(bin, mapped);
    }

    fn note_models(&self, bin: &Path, models: &[Offer]) {
        host::remember(bin, models);
    }

    fn drain_notices(&self) -> Vec<TurnNotice> {
        self.gate
            .notices()
            .into_iter()
            .map(|n| TurnNotice { kind: "gate_notice", text: n.text })
            .collect()
    }
}

pub(crate) fn turn(m: Message<'_>) -> Result<CliInvocationOutcome, String> {
    let name = m.program.label();
    let place = Place {
        cfg: m.cfg,
        db: m.db,
        actor: m.actor,
        dot: m.dot,
        thread: m.thread,
        turn: m.turn,
        folder: m.folder,
        project: m.project,
    };
    let (gate, words) = Gate::new(&place, name, m.only_looks)?;
    let daemon_host = Arc::new(DaemonHost {
        gate,
        questions: m.questions.cloned(),
        dot: m.dot.into(),
        thread: m.thread.into(),
    });

    let mut answer = String::new();
    let mut tools_used = Vec::new();
    let mut tools_used_omitted = 0u32;
    let mut tool_outputs = Vec::new();
    let mut thinking = false;
    let mut started: HashMap<String, (String, Instant)> = HashMap::new();
    let label = m.program.id().to_string();

    let trust_dir = m.project.map(|_| m.db.data_dir());
    let req = AcpTurnRequest {
        agent: Agent::Acp(m.program),
        bin: m.bin,
        folder: m.folder,
        trust_data: trust_dir.as_deref(),
        eva_version: crate::VERSION,
        only_looks: m.only_looks,
        model: m.model,
        effort: None,
        goes_on: m.goes_on,
        prompt: m.prompt,
        images: &[],
        cancel: m.cancel,
    };

    let mut emit = |update: TurnUpdate| match update {
        TurnUpdate::Tick => words.pass_on(m.progress),
        TurnUpdate::Doing(text) => (m.progress)("routing", &text, Some(&label)),
        TurnUpdate::Thought(_) => {
            if !std::mem::replace(&mut thinking, true) {
                (m.progress)("thinking", "Thinking…", Some(&label));
            }
        }
        TurnUpdate::Text(text) => {
            thinking = false;
            answer.push_str(&text);
            (m.on_delta)(&text);
        }
        TurnUpdate::StepStarted { id, summary, .. } => {
            thinking = false;
            if !answer.is_empty() && !answer.ends_with("\n\n") {
                let sep = if answer.ends_with('\n') { "\n" } else { "\n\n" };
                answer.push_str(sep);
                (m.on_delta)(sep);
            }
            (m.progress)("tools", &summary, Some(&label));
            started.insert(id, (summary, Instant::now()));
        }
        TurnUpdate::StepChanged { id, summary, .. } => {
            thinking = false;
            if let Some((title, _)) = started.get_mut(&id) {
                *title = summary;
            }
        }
        TurnUpdate::StepFinished { id, tool, summary, failed, output, allowed_by_hand } => {
            thinking = false;
            let (title, took) = started
                .remove(&id)
                .map_or_else(|| (summary, 0), |(t, at)| (t, at.elapsed().as_millis() as u64));
            if !failed && tool_outputs.len() < RESULTS && !output.trim().is_empty() {
                tool_outputs.push(output.trim().chars().take(RESULT).collect());
            }
            let step = ToolUsageRecord {
                allowed: allowed_by_hand,
                name: tool.into(),
                summary: title.clone(),
                duration_ms: took,
                failed,
            };
            record_tool_usage(&mut tools_used, &mut tools_used_omitted, step);
            (m.progress)(crate::activity::finished_stage(failed), &title, Some(&label));
        }
        TurnUpdate::Plan(_)
        | TurnUpdate::Usage(_)
        | TurnUpdate::RateLimit(_)
        | TurnUpdate::Notice(_) => {}
    };

    let outcome = eva_programs::run_acp_turn(req, daemon_host, &mut emit).map_err(|e| e.message)?;
    let notices = outcome
        .notices
        .into_iter()
        .map(|n| MessageNotice::new(n.kind, n.text))
        .collect();
    let reported_cost_usd = outcome.usage.as_ref()
        .and_then(|used| used.cost.as_ref())
        .filter(|(amount, currency)| *amount > 0.0 && (currency.is_empty() || currency.eq_ignore_ascii_case("USD")))
        .map(|(amount, _)| *amount);
    let usage = outcome.usage.as_ref().filter(|used| used.input_tokens + used.cached_read_tokens + used.output_tokens > 0).map(|used| {
        let prompt = used.input_tokens + used.cached_read_tokens;
        eva_harness::Usage { prompt_tokens: prompt, completion_tokens: used.output_tokens, total_tokens: prompt + used.output_tokens, cached_tokens: used.cached_read_tokens }
    });
    Ok(CliInvocationOutcome {
        answer,
        model_used: outcome.model_used,
        tools_used,
        tools_used_omitted,
        tool_outputs,
        cancelled: outcome.cancelled,
        notices,
        session: outcome.session,
        usage,
        reported_cost_usd,
        ..Default::default()
    })
}

fn questions(program_label: &str, form: &Form) -> QuestionBatch {
    let questions = form
        .fields
        .iter()
        .map(|field| QuestionItem {
            id: field.name.clone(),
            header: field.header.clone(),
            prompt: field.label.clone(),
            options: field
                .options
                .iter()
                .enumerate()
                .map(|(idx, (value, label))| QuestionOption {
                    id: value.clone(),
                    label: label.clone(),
                    description: field.option_descriptions.get(idx).cloned().flatten(),
                    recommended: field.value.as_ref().is_some_and(|preset| preset == value),
                })
                .collect(),
            multi_select: field.kind == "checkbox",
            allow_other: field.allow_other || field.options.is_empty(),
            placeholder: field
                .value
                .as_ref()
                .filter(|_| field.options.is_empty())
                .map(|value| value.as_str().map_or_else(|| value.to_string(), str::to_string)),
        })
        .collect();
    QuestionBatch {
        id: String::new(),
        title: Some(format!("{program_label} asks")),
        intro: Some(form.message.clone()).filter(|text| !text.trim().is_empty()),
        questions,
    }
}

/// Where the last message of a chat left an agent's own conversation. Only its number is kept here;
/// what was said stays with the agent.
#[derive(Serialize, Deserialize)]
pub(crate) struct Kept {
    session: String,
    folder: PathBuf,
    /// Eva's saved answer after which the conversation stands. Another one in between, or one that
    /// is gone, means that the agent does not know the chat as it is now.
    answer: i64,
}

impl Kept {
    fn file(data: &Path, program: Program, dot: &str, thread: &str) -> PathBuf {
        let key: String = crate::harness_chat::session_id_for_thread(dot, thread)
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || "-_".contains(c) { c } else { '-' })
            .collect();
        data.join("harness-sessions")
            .join(format!("{}-{key}.json", program.id()))
    }

    pub(crate) fn find(
        data: &Path,
        program: Program,
        dot: &str,
        thread: &str,
        folder: &Path,
        before: &[ChatMessage],
    ) -> Option<String> {
        let kept: Self =
            serde_json::from_slice(&std::fs::read(Self::file(data, program, dot, thread)).ok()?)
                .ok()?;
        (kept.folder == folder && before.last().is_some_and(|last| last.id == kept.answer))
            .then_some(kept.session)
    }

    pub(crate) fn save(
        data: &Path,
        program: Program,
        dot: &str,
        thread: &str,
        folder: &Path,
        session: &str,
        answer: i64,
    ) {
        let file = Self::file(data, program, dot, thread);
        if session.is_empty() {
            let _ = std::fs::remove_file(file);
            return;
        }
        let kept = Self { session: session.into(), folder: folder.into(), answer };
        let _ = std::fs::create_dir_all(data.join("harness-sessions")).and_then(|()| {
            std::fs::write(file, serde_json::to_vec(&kept).unwrap_or_default())
        });
    }
}

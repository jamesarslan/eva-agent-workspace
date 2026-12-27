//! Folder-chat and `eva run` integration for signed-in vendor coding programs (`eva-programs`).
//!
//! Handles cached + background discovery for `/model` and the first-run list, interactive turns
//! with Eva's approval/question cards and judge, session persistence + `eva resume`, mid-chat
//! handover from another model, and headless `eva run --model <program>`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::Duration;

use eva_acp::{Form, Offer as AcpOffer};
use eva_approvals::{decide, judge_request, Boxes, Mode, ScopedGrant, Verdict};
use eva_harness::{
    HarnessEvent, Message as Said, QuestionBatch, QuestionItem, QuestionOption, Session, ToolKind,
};
use base64::Engine as _;
use eva_programs::probe::{
    merge_agy_models, models_from_offers, probe_one, Cache, CachedProgram, SignIn,
};
use eva_programs::process::PROBE_TIMEOUT;
use eva_programs::words::{relative_path, running_summary};
use eva_programs::{
    handoff_summary, run_acp_turn, run_claude_turn, AcpTurnRequest, Agent, ClaudeTurnRequest,
    ErrorKind, ImageBlock, ProgramModel, Step as ProgramStep, TurnError, TurnHost, TurnOutcome,
    TurnUpdate,
};
use eva_tui::panels::{Step, StepKind, StepState};
use eva_turns::LiveMeter;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::asking_off::LocalAsking;
use crate::chat::turn::{Approval, Decision, Questions, TurnEvent};
use crate::front::models::{Chosen, Offer};
use crate::harness_cmd::ALLOW_ONCE;

/// Short wait used by the first-run "Found so far:" summary so a hanging program never delays it.
pub(crate) const FIRST_SCREEN_PROBE: Duration = Duration::from_secs(3);

/// What is kept beside a saved JSONL chat file so the next message continues the vendor program's
/// own conversation (including across `eva resume`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct KeptProgram {
    pub(crate) program: String,
    pub(crate) session: String,
    pub(crate) folder: PathBuf,
    /// Number of messages in the JSONL chat right after this program answered. If another model
    /// answers in between, the count no longer matches and the next message hands over instead.
    pub(crate) messages: usize,
    /// Last cumulative `total_cost_usd` reported by Claude Code on this conversation so each
    /// resumed turn counts only its own delta.
    #[serde(default)]
    pub(crate) total_cost_usd: f64,
}

impl KeptProgram {
    pub(crate) fn load(session_path: &Path) -> Option<Self> {
        let raw = eva_harness::beside(session_path, "program")?;
        serde_json::from_str(&raw).ok()
    }

    pub(crate) fn save(&self, session_path: &Path) {
        if self.session.is_empty() {
            return;
        }
        if let Ok(raw) = serde_json::to_string(self) {
            let _ = eva_harness::keep_beside(session_path, "program", &raw);
        }
    }

    /// Forget the saved program session so the next message starts fresh with a handover.
    pub(crate) fn clear(session_path: &Path) {
        let _ = std::fs::remove_file(session_path.with_extension("program"));
    }
}

/// Binary lookup seam so unit tests can inject stand-in binaries without touching the host `PATH`.
pub(crate) fn find_bin(agent: Agent) -> Option<PathBuf> {
    crate::program_lookup::find_agent(agent.binary())
}

/// Model offers immediately available from `<EVA_HOME>/program-states.json` without spawning any
/// program. Only includes programs whose binary is still installed at the same path and whose last
/// known state was `SignIn::Yes`.
pub(crate) fn cached_offers(data: &Path) -> Vec<Offer> {
    cached_offers_with(data, find_bin)
}

pub(crate) fn cached_offers_with(
    data: &Path,
    finder: impl Fn(Agent) -> Option<PathBuf>,
) -> Vec<Offer> {
    let cache = Cache::load(data);
    let mut offers = Vec::new();
    for agent in Agent::ALL {
        let Some(bin) = finder(agent) else { continue };
        let Some(entry) = cache.get(agent, &bin) else { continue };
        if entry.sign_in == SignIn::Yes {
            offers.extend(offers_for(agent, &entry.models));
        }
    }
    offers
}

/// Build `/model` [`Offer`] rows for one signed-in `agent` and its reported `models`.
pub(crate) fn offers_for(agent: Agent, models: &[ProgramModel]) -> Vec<Offer> {
    let place = agent.label().to_string();
    let price = agent.price().to_string();
    let also = format!("{} {} {}", agent.id(), agent.binary(), agent.aliases());
    if models.is_empty() {
        let chosen = Chosen {
            program: agent.id().into(),
            name: place.clone(),
            cost: price.clone(),
            ..Chosen::default()
        };
        return vec![Offer::of_program(
            chosen,
            place,
            price,
            String::new(),
            Vec::new(),
            String::new(),
            also,
        )];
    }
    models
        .iter()
        .map(|model| {
            let label = if model.label.trim().is_empty() {
                model.id.clone()
            } else {
                model.label.clone()
            };
            let room = model
                .context
                .or_else(|| {
                    (!model.resolved.is_empty())
                        .then(|| eva_turns::usual_context(&model.resolved).map(|c| c as u64))
                        .flatten()
                })
                .or_else(|| eva_turns::usual_context(&model.id).map(|c| c as u64))
                .or_else(|| eva_turns::usual_context(&label).map(|c| c as u64))
                .map(|ctx| format!("room {}", eva_tui::count(ctx)))
                .unwrap_or_default();
            let chosen = Chosen {
                program: agent.id().into(),
                model: model.id.clone(),
                name: label,
                cost: price.clone(),
                ..Chosen::default()
            };
            Offer::of_program(
                chosen,
                place.clone(),
                price.clone(),
                room,
                model.efforts.clone(),
                model.default_effort.clone(),
                also.clone(),
            )
        })
        .collect()
}

/// Probe one program right away (e.g. after `/login <name>` or `/logout <name>`) and update the
/// disk cache so `/model` shows its fresh state at once.
pub(crate) fn refresh_one(data: &Path, engine_id: &str) {
    refresh_one_with(data, engine_id, find_bin, PROBE_TIMEOUT);
}

pub(crate) fn refresh_one_with(
    data: &Path,
    engine_id: &str,
    finder: impl Fn(Agent) -> Option<PathBuf>,
    timeout: Duration,
) {
    let Some(agent) = Agent::parse(engine_id) else { return };
    let Some(bin) = finder(agent) else {
        Cache::forget(data, agent);
        return;
    };
    let result = probe_one(agent, &bin, env!("CARGO_PKG_VERSION"), timeout);
    Cache::save_one(data, agent, result.into_cached());
}

/// Probe all installed programs in parallel on background threads, updating the cache and sending
/// `(agent, Option<Vec<Offer>>)` over `on_result` as each program answers.
/// `Some(offers)` means signed in; `None` means signed out or missing (drop cached rows).
/// `SignIn::Unclear` (e.g. timeout/hang) leaves any previous state alone without blocking others.
pub(crate) fn probe_all(
    data: &Path,
    timeout: Duration,
    send: Sender<(Agent, Option<Vec<Offer>>)>,
) {
    // Tests never touch real user binaries on the host PATH.
    if cfg!(test) {
        return;
    }
    probe_all_with(data, timeout, Arc::new(find_bin), send);
}

pub(crate) fn probe_all_with(
    data: &Path,
    timeout: Duration,
    finder: Arc<dyn Fn(Agent) -> Option<PathBuf> + Send + Sync>,
    send: Sender<(Agent, Option<Vec<Offer>>)>,
) {
    for agent in Agent::ALL {
        let Some(bin) = finder(agent) else {
            Cache::forget(data, agent);
            continue;
        };
        let data = data.to_path_buf();
        let send = send.clone();
        std::thread::spawn(move || {
            let result = probe_one(agent, &bin, env!("CARGO_PKG_VERSION"), timeout);
            match result.sign_in {
                SignIn::Yes => {
                    let offers = offers_for(agent, &result.models);
                    Cache::save_one(&data, agent, result.into_cached());
                    let _ = send.send((agent, Some(offers)));
                }
                SignIn::No => {
                    Cache::save_one(&data, agent, result.into_cached());
                    let _ = send.send((agent, None));
                }
                SignIn::Unclear => {}
            }
        });
    }
}

/// Verify that a chosen program is installed and return its [`Agent`] and binary path.
pub(crate) fn reach(chosen: &Chosen) -> Result<(Agent, PathBuf), String> {
    reach_with(chosen, find_bin)
}

pub(crate) fn reach_with(
    chosen: &Chosen,
    finder: impl Fn(Agent) -> Option<PathBuf>,
) -> Result<(Agent, PathBuf), String> {
    let agent = Agent::parse(&chosen.program)
        .ok_or_else(|| format!("Unknown program \"{}\".", chosen.program))?;
    let bin = finder(agent).ok_or_else(|| eva_programs::not_installed(agent))?;
    Ok((agent, bin))
}

/// Build the session header `(encoded_model, settings)` for a program choice so `eva resume` opens
/// the chat with the exact same program, model, and effort.
pub(crate) fn session_header(chosen: &Chosen) -> (String, BTreeMap<String, String>) {
    let mut settings = BTreeMap::new();
    settings.insert("program".into(), chosen.program.clone());
    if !chosen.name.is_empty() {
        settings.insert("program_name".into(), chosen.name.clone());
    }
    if !chosen.effort.is_empty() {
        settings.insert("thinking".into(), chosen.effort.clone());
    }
    let model = if chosen.model.is_empty() {
        chosen.program.clone()
    } else {
        chosen.model.clone()
    };
    (
        crate::harness_cmd::encode_session_model(crate::settings_cmd::Provider::Local, &model),
        settings,
    )
}

/// What prior user/assistant messages exist in `session` for handover when switching mid-chat.
pub(crate) fn prior_messages(session: &Session) -> Vec<(bool, String)> {
    session
        .messages()
        .iter()
        .filter_map(|msg| match msg {
            Said::User { content, .. } => Some((true, content.to_string())),
            Said::Assistant { content, .. } if !content.trim().is_empty() => {
                Some((false, content.to_string()))
            }
            _ => None,
        })
        .collect()
}

/// Folder-chat [`TurnHost`] bridging vendor program permissions and questions to Eva's local
/// `LocalAsking`, `eva_approvals`, `eva_judge`, and terminal `TurnEvent` cards.
pub(crate) struct LocalProgramHost {
    data: PathBuf,
    folder: PathBuf,
    agent: Agent,
    asking: Arc<LocalAsking>,
    send: Option<Sender<TurnEvent>>,
    allow_all: bool,
    allow_files: bool,
    refused_by_user: Arc<AtomicBool>,
    refused_log: Option<Arc<std::sync::Mutex<Vec<String>>>>,
}

impl LocalProgramHost {
    pub(crate) fn interactive(
        data: PathBuf,
        folder: PathBuf,
        agent: Agent,
        asking: Arc<LocalAsking>,
        send: Sender<TurnEvent>,
        allow_all: bool,
        allow_files: bool,
        refused_by_user: Arc<AtomicBool>,
    ) -> Self {
        Self {
            data,
            folder,
            agent,
            asking,
            send: Some(send),
            allow_all,
            allow_files,
            refused_by_user,
            refused_log: None,
        }
    }

    pub(crate) fn headless(
        data: PathBuf,
        folder: PathBuf,
        agent: Agent,
        asking: Arc<LocalAsking>,
        allow_all: bool,
        allow_files: bool,
        refused_log: Arc<std::sync::Mutex<Vec<String>>>,
    ) -> Self {
        Self {
            data,
            folder,
            agent,
            asking,
            send: None,
            allow_all,
            allow_files,
            refused_by_user: Arc::new(AtomicBool::new(false)),
            refused_log: Some(refused_log),
        }
    }

    fn note_refused(&self, summary: &str) {
        if let Some(log) = &self.refused_log {
            log.lock().unwrap_or_else(|e| e.into_inner()).push(summary.to_string());
        }
    }

    fn scoped_grant(
        &self,
        step: &ProgramStep,
        judged: &eva_approvals::Step,
        target_folder: &Path,
        opened: &[PathBuf],
    ) -> Option<ScopedGrant> {
        if judged.refused().is_some() || judged.irreversible() {
            return None;
        }
        if let Some((path, content)) = step.exact_write() {
            if judged.kind != eva_approvals::Kind::Edit || !judged.findings.is_empty() {
                return None;
            }
            let args = json!({ "path": path, "content": content });
            let call_step = eva_approvals::judge_call("write_file", &args, target_folder);
            if call_step.kind != eva_approvals::Kind::Edit || !call_step.findings.is_empty() {
                return None;
            }
            return eva_approvals::scoped_grant("write_file", &args, &call_step, &self.folder, opened);
        }
        if let Some(args) = scoped_app_args(step) {
            let call_step = eva_approvals::judge_call("run_command", &args, &self.folder);
            let from_judged =
                eva_approvals::scoped_grant("run_command", &args, judged, &self.folder, opened)?;
            let from_call = eva_approvals::scoped_grant(
                "run_command",
                &args,
                &call_step,
                &self.folder,
                opened,
            )?;
            return (from_judged == from_call).then_some(from_judged);
        }
        None
    }
}

/// Select an explicitly opened folder for a single clear path step without following links.
fn opened_target_folder(step: &ProgramStep, opened: &[PathBuf]) -> Option<PathBuf> {
    if opened.is_empty()
        || step.subject.unclear.is_some()
        || step.subject.paths.len() != 1
        || !matches!(step.tool, "write_file" | "read" | "grep")
    {
        return None;
    }
    eva_approvals::opened_folder_for(step.tool, &json!({ "path": step.subject.paths[0] }), opened)
}

/// Extract exact `run_command` arguments for a clear shell command so `scoped_grant` can check
/// whether it is a literal allowlisted local app launch.
fn scoped_app_args(step: &ProgramStep) -> Option<Value> {
    if step.tool != "bash"
        || !step.also.is_empty()
        || !step.change.is_empty()
        || step.subject.unclear.is_some()
        || eva_approvals::leaves_out(step.tool, &step.detail)
    {
        return None;
    }
    let cmd = step.command.as_deref()?;
    if step.subject.command.as_deref() != Some(cmd) {
        return None;
    }
    if step.detail.strip_prefix("Command:").map(str::trim) != Some(cmd) {
        return None;
    }
    Some(json!({ "program": "bash", "args": ["-c", cmd] }))
}

impl TurnHost for LocalProgramHost {
    fn approve(&self, step: &ProgramStep, gone: Arc<AtomicBool>) -> (bool, bool) {
        let tool_kind = match step.tool {
            "read" | "grep" => ToolKind::ReadOnly,
            "write_file" | "edit" | "delete_file" | "move_file" => ToolKind::FileWrite,
            _ => ToolKind::Command,
        };
        let opened = self.asking.opened().folders();
        let added = opened_target_folder(step, &opened);
        let target_folder = added.as_deref().unwrap_or(&self.folder);
        let starts = step
            .command
            .as_deref()
            .is_some_and(|line| eva_trust::git_starts(&self.data, target_folder, line));
        let judged = judge_request(step.tool, &step.subject, target_folder)
            .with(starts.then_some(eva_approvals::reason::FOLDER_PROGRAMS));

        if judged.refused().is_some() {
            self.note_refused(&step.subject.summary);
            return (false, false);
        }

        // "Plans only" blocks mutating steps in every mode.
        if self.asking.plans() {
            let allow = step.subject.read_only
                && matches!(
                    judged.kind,
                    eva_approvals::Kind::Look | eva_approvals::Kind::Web | eva_approvals::Kind::Check
                )
                && judged.findings.is_empty();
            if !allow {
                self.note_refused(&step.subject.summary);
            }
            return (allow, false);
        }

        if self.allow_all {
            return (true, false);
        }
        if self.allow_files && tool_kind == ToolKind::FileWrite {
            return (true, false);
        }

        if self.asking.runs(&judged) {
            self.asking.note(step.subject.summary.clone());
            return (true, false);
        }

        // In Smart mode let Eva's judge look before asking the person.
        let args_json = match &step.command {
            Some(cmd) => json!({"command": cmd}),
            None => match &step.subject.path {
                Some(path) => json!({"path": path}),
                None => json!({}),
            },
        };
        let looked = self
            .asking
            .second_look(judged, step.tool, &args_json, target_folder);
        let judged = looked.step;
        if judged.refused().is_some() {
            self.note_refused(&step.subject.summary);
            return (false, false);
        }

        let kept = eva_approvals::asked_each_time(&judged.findings);
        let grant = self.scoped_grant(step, &judged, target_folder, &opened);
        if grant.as_ref().is_some_and(|grant| self.asking.has_scoped(grant)) {
            self.asking.note(step.subject.summary.clone());
            return (true, false);
        }

        if !looked.why.is_empty() && self.asking.judge(&judged) == Verdict::Run {
            self.asking.note(format!(
                "{} ({})",
                step.subject.summary,
                looked.why.trim_end_matches('.')
            ));
            return (true, false);
        }

        let why = match self.asking.judge(&judged) {
            Verdict::Run => {
                if self.asking.full() && !judged.findings.is_empty() {
                    self.asking.note(step.subject.summary.clone());
                }
                return (true, false);
            }
            Verdict::Refuse(_) => {
                self.note_refused(&step.subject.summary);
                return (false, false);
            }
            Verdict::Ask(why) => Some(why).filter(|_| self.asking.mode() != Mode::Strict),
        };

        let Some(send) = &self.send else {
            self.note_refused(&step.subject.summary);
            return (false, false);
        };

        if gone.load(Ordering::Relaxed) {
            return (false, false);
        }

        let detail = [step.detail.as_str(), step.also.as_str()]
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join("\n\n");
        let why_text = self
            .asking
            .why(&judged)
            .or_else(|| why.map(str::to_owned))
            .or_else(|| kept.map(str::to_owned))
            .unwrap_or_default();
        let covered = decide(Mode::Everything(Boxes::default()), &judged) == Verdict::Run;
        let always = grant.as_ref().map(ScopedGrant::label);
        let scope_key_before = self.asking.grant_context();

        let (reply_tx, reply_rx) = channel();
        let all_tx = reply_tx.clone();
        let gone_check = Arc::clone(&gone);
        let approval = Approval {
            title: format!("{}: {}", self.agent.label(), step.subject.summary),
            detail: if !step.change.is_empty() && !detail.contains(&step.change) {
                format!("{detail}\n{}", step.change)
            } else {
                detail
            },
            change: None,
            cut: false,
            why: why_text,
            yes: ALLOW_ONCE.into(),
            no: None,
            always,
            tool: false,
            everything: covered.then(|| {
                self.asking.offer(move || {
                    let _ = all_tx.send(Decision::Once);
                })
            }).flatten(),
            until: None,
            reply: Box::new(move |decision| reply_tx.send(decision).map_err(|e| e.to_string())),
            local: None,
            gone: Box::new(move || {
                gone_check
                    .load(Ordering::Relaxed)
                    .then(|| "The agent took the question back.".into())
            }),
        };

        if send.send(TurnEvent::Approval(approval)).is_err() {
            return (false, false);
        }
        loop {
            if gone.load(Ordering::Relaxed) {
                return (false, false);
            }
            match reply_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(Decision::Once) => return (true, true),
                Ok(Decision::Always) => {
                    let fresh_opened = self.asking.opened().folders();
                    let fresh_added = opened_target_folder(step, &fresh_opened);
                    let fresh_target = fresh_added.as_deref().unwrap_or(&self.folder);
                    let fresh_starts = step
                        .command
                        .as_deref()
                        .is_some_and(|line| eva_trust::git_starts(&self.data, fresh_target, line));
                    let mut fresh_judged = judge_request(step.tool, &step.subject, fresh_target)
                        .with(fresh_starts.then_some(eva_approvals::reason::FOLDER_PROGRAMS));
                    for finding in &judged.findings {
                        if !fresh_judged.findings.contains(finding) {
                            fresh_judged.findings.push(*finding);
                        }
                    }
                    if fresh_judged.refused().is_some() {
                        self.note_refused(&step.subject.summary);
                        return (false, false);
                    }
                    if let Some(offered) = grant.as_ref() {
                        if !self.asking.plans()
                            && self.asking.grant_context() == scope_key_before
                            && self
                                .scoped_grant(step, &fresh_judged, fresh_target, &fresh_opened)
                                .is_some_and(|fresh| &fresh == offered)
                        {
                            self.asking.allow_pending(offered.clone(), scope_key_before);
                        }
                    }
                    return (true, true);
                }
                Ok(Decision::Tool) => return (true, true),
                Ok(choice @ (Decision::No | Decision::Instead(_))) => {
                    if let Decision::Instead(text) = choice {
                        let _ = send.send(TurnEvent::FollowUp(text));
                    }
                    self.refused_by_user.store(true, Ordering::Relaxed);
                    self.note_refused(&step.subject.summary);
                    return (false, false);
                }
                Ok(Decision::Later) => {
                    self.note_refused(&step.subject.summary);
                    return (false, false);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return (false, false),
            }
        }
    }

    fn ask_form(
        &self,
        form: &Form,
        program_label: &str,
        gone: Arc<AtomicBool>,
    ) -> Option<Map<String, Value>> {
        let send = self.send.as_ref()?;
        if gone.load(Ordering::Relaxed) {
            return None;
        }
        let batch = form_to_batch(program_label, form);
        let (reply_tx, reply_rx) = channel();
        let questions = Questions {
            batch,
            reply: Box::new(move |response| reply_tx.send(response).map_err(|e| e.to_string())),
        };
        if send.send(TurnEvent::Questions(questions)).is_err() {
            return None;
        }
        let given = loop {
            if gone.load(Ordering::Relaxed) {
                return None;
            }
            match reply_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(response) => break response,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        };
        if given.cancelled {
            return None;
        }
        Some(
            form.answers(
                &given
                    .answers
                    .into_iter()
                    .map(|one| {
                        let own = one.custom_text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
                        let val = match (one.selected.is_empty(), own) {
                            (true, Some(text)) => json!(text),
                            (false, Some(text)) => {
                                let mut all = one.selected;
                                all.push(text);
                                json!(all)
                            }
                            (_, None) if one.selected.len() == 1 => json!(one.selected[0]),
                            (_, None) => json!(one.selected),
                        };
                        (one.question_id, val)
                    })
                    .collect(),
            ),
        )
    }

    fn supports_forms(&self) -> bool {
        self.send.is_some()
    }

    fn note_sign_in(&self, bin: &Path, sign_in: SignIn) {
        let cache = Cache::load(&self.data);
        let mut entry = cache
            .get(self.agent, bin)
            .cloned()
            .unwrap_or_else(|| CachedProgram { bin: bin.to_path_buf(), ..Default::default() });
        entry.sign_in = sign_in;
        if sign_in == SignIn::No {
            entry.models.clear();
        }
        Cache::save_one(&self.data, self.agent, entry);
    }

    fn note_models(&self, bin: &Path, models: &[AcpOffer]) {
        if models.is_empty() {
            return;
        }
        let cache = Cache::load(&self.data);
        let mut entry = cache
            .get(self.agent, bin)
            .cloned()
            .unwrap_or_else(|| CachedProgram {
                bin: bin.to_path_buf(),
                sign_in: SignIn::Yes,
                ..Default::default()
            });
        entry.sign_in = SignIn::Yes;
        entry.models = if self.agent == Agent::Antigravity {
            merge_agy_models(&entry.models, models)
        } else {
            models_from_offers(models)
        };
        Cache::save_one(&self.data, self.agent, entry);
    }
}

fn form_to_batch(program_label: &str, form: &Form) -> QuestionBatch {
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

/// Map a canonical program tool name (`"bash"`, `"read"`, `"edit"`, `"write_file"`, `"grep"`, …)
/// to Eva's TUI [`StepKind`].
fn program_step_kind(tool: &str) -> StepKind {
    match tool {
        "read" | "glob" | "list_dir" => StepKind::Read,
        "grep" => StepKind::Search,
        "edit" | "write_file" | "delete_file" | "move_file" => StepKind::Change,
        "bash" => StepKind::Run,
        "read_page" | "web_search" => StepKind::Web,
        other => StepKind::named(eva_harness::step_kind(other)),
    }
}

fn sanitize_step_running(tool: &str, summary: &str) -> String {
    let words = running_summary(summary);
    if tool == "bash" {
        eva_approvals::visible_command(&words)
    } else {
        eva_approvals::visible(&words)
    }
}

fn sanitize_step_done(tool: &str, summary: &str) -> String {
    if tool == "bash" {
        eva_approvals::visible_command(summary)
    } else {
        eva_tui::clean(summary)
    }
}

/// Maximum size of a picture attachment sent inline as base64 (20 MiB).
const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

/// Prepare attached pictures and files for a vendor program turn.
/// Pictures become [`ImageBlock`]s; other files are passed by path; anything unreadable or
/// unsupported produces a plain one-line notice.
pub(crate) fn prepare_attachments(
    folder: &Path,
    files: &[eva_tui::Attached],
) -> (Vec<ImageBlock>, Vec<String>, Vec<String>) {
    let mut images = Vec::new();
    let mut file_paths = Vec::new();
    let mut skipped = Vec::new();

    for file in files {
        let display = if file.name.is_empty() {
            file.path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.word.to_string())
        } else {
            file.name.clone()
        };
        let ext = file
            .path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let is_picture = file.word == "Picture"
            || matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp");
        if !is_picture {
            let shown = relative_path(&file.path.to_string_lossy(), folder);
            file_paths.push(format!("Attached file: {shown}"));
            continue;
        }
        let Ok(meta) = std::fs::metadata(&file.path) else {
            skipped.push(format!("Could not attach {display}: file not found."));
            continue;
        };
        if meta.len() > MAX_IMAGE_BYTES {
            skipped.push(format!("Could not attach {display}: picture is larger than 20 MB."));
            continue;
        }
        let Ok(bytes) = std::fs::read(&file.path) else {
            skipped.push(format!("Could not attach {display}: could not read the file."));
            continue;
        };
        let Some(mime) = image_mime(&ext, &bytes) else {
            skipped.push(format!("Could not attach {display}: unsupported picture format."));
            continue;
        };
        let data_base64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        images.push(ImageBlock {
            name: display,
            mime_type: mime.into(),
            data_base64,
        });
    }
    (images, file_paths, skipped)
}

fn image_mime(ext: &str, bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    match ext {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// Normalize a program model identifier for `eva_turns::prices::lookup_price`:
/// strips vendor prefixes (`agy/`, `claude/`), strips trailing effort suffixes
/// (`-low`, `-medium`, `-high`, `-xhigh`, `-max`), and also tries dot-separated version numbers
/// (`claude-opus-5-5` -> `claude-opus-5.5`).
pub(crate) fn program_price_candidates(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let without_vendor = trimmed.rsplit_once('/').map_or(trimmed, |(_, rest)| rest);
    let lower = without_vendor.to_ascii_lowercase();
    let stripped = eva_router::EFFORT_LEVELS
        .into_iter()
        .find_map(|lvl| lower.strip_suffix(&format!("-{lvl}")))
        .unwrap_or(&lower)
        .to_string();
    let mut out = vec![stripped.clone()];
    // Convert trailing `-<digits>-<digits>` version pairs to `-<digits>.<digits>`
    // (e.g. `claude-opus-5-5` -> `claude-opus-5.5`).
    let parts: Vec<&str> = stripped.split('-').collect();
    if parts.len() >= 3 {
        let mut dotted = Vec::with_capacity(parts.len());
        let mut i = 0;
        let mut changed = false;
        while i < parts.len() {
            if i + 1 < parts.len()
                && !parts[i].is_empty()
                && parts[i].bytes().all(|b| b.is_ascii_digit())
                && !parts[i + 1].is_empty()
                && parts[i + 1].bytes().all(|b| b.is_ascii_digit())
            {
                dotted.push(format!("{}.{}", parts[i], parts[i + 1]));
                changed = true;
                i += 2;
            } else {
                dotted.push(parts[i].to_string());
                i += 1;
            }
        }
        if changed {
            let joined = dotted.join("-");
            if !out.contains(&joined) {
                out.push(joined);
            }
        }
    }
    out
}

pub(crate) fn lookup_program_price(
    model_used: &str,
    chosen_model: &str,
) -> Option<eva_turns::prices::ModelPrice> {
    for raw in [model_used, chosen_model] {
        for cand in program_price_candidates(raw) {
            if let Some(price) = eva_turns::prices::lookup_price(None, &cand) {
                return Some(price);
            }
        }
    }
    None
}

/// Claude Code reports cumulative `total_cost_usd` across resumed turns; return only this turn's
/// delta (if the total shrank, a new conversation began).
pub(crate) fn claude_turn_cost(reported_total: f64, prev_total: f64) -> f64 {
    if reported_total >= prev_total {
        (reported_total - prev_total).max(0.0)
    } else {
        reported_total.max(0.0)
    }
}

fn context_size_for(usage: &eva_acp::Usage, model_used: &str, chosen: &Chosen) -> u64 {
    if usage.size > 0 {
        return usage.size;
    }
    for candidate in [model_used, chosen.model.as_str(), chosen.name.as_str()] {
        for key in program_price_candidates(candidate) {
            if let Some(ctx) = eva_turns::usual_context(&key) {
                return ctx as u64;
            }
        }
        if let Some(ctx) = eva_turns::usual_context(candidate) {
            return ctx as u64;
        }
    }
    0
}

/// Record a finished program turn's tokens, worth/cost, and context fullness into `meter`.
/// Returns the latest cumulative `total_cost_usd` (for Claude Code `.program` persistence).
pub(crate) fn record_program_usage(
    meter: &LiveMeter,
    agent: Agent,
    model_used: &str,
    chosen: &Chosen,
    usage: Option<&eva_acp::Usage>,
    prev_claude_total: f64,
) -> f64 {
    let Some(u) = usage else {
        return prev_claude_total;
    };
    let size = context_size_for(u, model_used, chosen);
    if size > 0 && u.used > 0 {
        meter.set_context(u.used, size);
    }
    let read = u.input_tokens + u.cached_write_tokens;
    let reused = u.cached_read_tokens;
    let written = u.output_tokens;
    let has_tokens = read > 0 || reused > 0 || written > 0;
    let harness_usage = has_tokens.then(|| {
        let prompt = read + reused;
        eva_harness::Usage {
            prompt_tokens: prompt,
            completion_tokens: written,
            total_tokens: prompt + written,
            cached_tokens: reused,
        }
    });
    let in_plan = agent.in_plan();
    let mut next_claude_total = prev_claude_total;
    let dollars = match (&u.cost, agent) {
        (Some((total, cur)), Agent::Claude)
            if *total > 0.0 && (cur.is_empty() || cur.eq_ignore_ascii_case("USD")) =>
        {
            next_claude_total = *total;
            Some(claude_turn_cost(*total, prev_claude_total))
        }
        (Some((amount, cur)), _)
            if *amount > 0.0 && (cur.is_empty() || cur.eq_ignore_ascii_case("USD")) =>
        {
            Some(*amount)
        }
        _ if has_tokens => lookup_program_price(model_used, &chosen.model)
            .map(|price| price.dollars(read, reused, written).0),
        _ => None,
    };
    if harness_usage.is_some() || dollars.is_some() {
        meter.record_external(harness_usage.as_ref(), dollars, in_plan);
    }
    next_claude_total
}

/// Result of one vendor program turn in folder chat.
pub(crate) struct FolderProgramRun {
    pub(crate) outcome: Result<TurnOutcome, TurnError>,
    pub(crate) events: Vec<HarnessEvent>,
    pub(crate) partial_answer: String,
    pub(crate) total_cost_usd: f64,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) handed_over: bool,
}

/// Execute one turn of `agent` for folder chat, translating streaming updates into `TurnEvent`s
/// sent over `send`, updating `meter`, and returning the outcome + recorded `HarnessEvent`s to
/// persist in the session.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_folder_turn(
    data: &Path,
    folder: &Path,
    agent: Agent,
    bin: &Path,
    chosen: &Chosen,
    only_looks: bool,
    show_permission_note: bool,
    user_text: &str,
    files: &[eva_tui::Attached],
    prior: &[(bool, String)],
    kept: Option<&KeptProgram>,
    asking: Arc<LocalAsking>,
    allow_all: bool,
    allow_files: bool,
    meter: &LiveMeter,
    send: Sender<TurnEvent>,
    cancel: &AtomicBool,
) -> FolderProgramRun {
    let same_session = kept.filter(|k| k.program == agent.id() && k.folder == folder);
    if show_permission_note && same_session.is_none() {
        if let Some(note) = agent.permission_note(asking.asks_all()) {
            let _ = send.send(TurnEvent::Note(note.into()));
        }
    }

    let (images, file_lines, skipped_notes) = prepare_attachments(folder, files);
    for note in skipped_notes {
        let _ = send.send(TurnEvent::Note(note));
    }
    let effective_text = if file_lines.is_empty() {
        user_text.to_string()
    } else if user_text.trim().is_empty() {
        file_lines.join("\n")
    } else {
        format!("{}\n\n{user_text}", file_lines.join("\n"))
    };

    let handed_over = same_session.is_none() && !prior.is_empty();
    let full_prompt = if handed_over {
        let _ = send.send(TurnEvent::Note(format!(
            "Handed over the conversation so far to {}.",
            agent.label()
        )));
        handoff_summary(prior, &effective_text)
    } else {
        effective_text.clone()
    };

    let refused_by_user = Arc::new(AtomicBool::new(false));
    let host = Arc::new(LocalProgramHost::interactive(
        data.to_path_buf(),
        folder.to_path_buf(),
        agent,
        asking,
        send.clone(),
        allow_all,
        allow_files,
        Arc::clone(&refused_by_user),
    ));

    let mut recorded_events: Vec<HarnessEvent> = Vec::new();
    let mut partial_answer = String::new();
    let mut emit = |update: TurnUpdate| match update {
        TurnUpdate::Tick => {}
        TurnUpdate::Doing(text) => {
            let _ = send.send(TurnEvent::Doing(text));
        }
        TurnUpdate::Text(text) => {
            partial_answer.push_str(&text);
            let _ = send.send(TurnEvent::Text(text));
        }
        TurnUpdate::Thought(text) => {
            let _ = send.send(TurnEvent::Thinking(text));
        }
        TurnUpdate::StepStarted { id, tool, summary } => {
            recorded_events.push(HarnessEvent::ToolStarted {
                tool_call_id: id.clone(),
                name: tool.into(),
                summary: summary.clone(),
            });
            let _ = send.send(TurnEvent::Step(Step {
                kind: program_step_kind(tool),
                ..Step::said(&id, StepState::Running, &sanitize_step_running(tool, &summary))
            }));
        }
        TurnUpdate::StepChanged { id, tool, summary } => {
            let _ = send.send(TurnEvent::Step(Step {
                kind: program_step_kind(tool),
                ..Step::said(&id, StepState::Running, &sanitize_step_running(tool, &summary))
            }));
        }
        TurnUpdate::StepFinished { id, tool, summary, failed, .. } => {
            recorded_events.push(HarnessEvent::ToolFinished {
                tool_call_id: id.clone(),
                name: tool.into(),
                ok: !failed,
                summary: summary.clone(),
                change: None,
                code: None,
            });
            let state = if failed { StepState::Failed } else { StepState::Done };
            let _ = send.send(TurnEvent::Step(Step {
                kind: program_step_kind(tool),
                ..Step::said(&id, state, &sanitize_step_done(tool, &summary))
            }));
        }
        TurnUpdate::Plan(entries) => {
            let items = entries
                .into_iter()
                .enumerate()
                .map(|(i, (title, status))| eva_harness::TodoItem {
                    id: format!("p{}", i + 1),
                    title,
                    status: eva_harness::TodoStatus::parse(&status).unwrap_or_default(),
                })
                .collect();
            let _ = send.send(TurnEvent::Todo(items));
        }
        TurnUpdate::Usage(u) => {
            let size = context_size_for(&u, &chosen.model, chosen);
            if size > 0 && u.used > 0 {
                meter.set_context(u.used, size);
            }
        }
        TurnUpdate::RateLimit(ev) => {
            eva_turns::plan_usage::record_claude_rate_limit(
                data,
                &ev,
                eva_turns::plan_usage::now_epoch(),
            );
        }
        TurnUpdate::Notice(notice) => {
            let _ = send.send(TurnEvent::Note(notice.text));
        }
    };

    let model = Some(chosen.model.as_str()).filter(|m| !m.is_empty());
    let effort = Some(chosen.effort.as_str()).filter(|e| !matches!(*e, "" | super::models::OWN));
    let outcome = match agent {
        Agent::Claude => run_claude_turn(
            ClaudeTurnRequest {
                bin,
                folder,
                data_dir: Some(data),
                only_looks,
                model,
                effort,
                resume_session: same_session.map(|k| k.session.as_str()),
                prompt: if same_session.is_some() { &effective_text } else { &full_prompt },
                images: &images,
                cancel,
            },
            host,
            &mut emit,
        ),
        Agent::Antigravity | Agent::Acp(_) => run_acp_turn(
            AcpTurnRequest {
                agent,
                bin,
                folder,
                trust_data: Some(data),
                eva_version: env!("CARGO_PKG_VERSION"),
                only_looks,
                model,
                effort,
                goes_on: same_session.map(|k| (k.session.as_str(), effective_text.as_str())),
                prompt: &full_prompt,
                images: &images,
                cancel,
            },
            host,
            &mut emit,
        ),
    };

    let prev_total = same_session.map_or(0.0, |k| k.total_cost_usd);
    let mut next_total = prev_total;
    if let Ok(out) = &outcome {
        next_total = record_program_usage(
            meter,
            agent,
            &out.model_used,
            chosen,
            out.usage.as_ref(),
            prev_total,
        );
        if !out.cancelled
            && out.answer.trim().is_empty()
            && refused_by_user.load(Ordering::Relaxed)
        {
            let _ = send.send(TurnEvent::Note(format!(
                "{} stopped after your No.",
                agent.label()
            )));
        }
    }

    FolderProgramRun {
        outcome,
        events: recorded_events,
        partial_answer,
        total_cost_usd: next_total,
        handed_over,
    }
}

/// Record a finished vendor program turn into the local JSONL `session` and update its `.program`
/// beside-file so `eva resume` and follow-up turns continue seamlessly.
pub(crate) fn record_turn(
    session: &mut Session,
    agent: Agent,
    folder: &Path,
    user_text: &str,
    outcome: &TurnOutcome,
    events: &[HarnessEvent],
    total_cost_usd: f64,
) {
    let _ = session.append_message(Said::user(user_text));
    for ev in events {
        let _ = session.append_event(ev.clone());
    }
    if !outcome.answer.trim().is_empty() {
        let _ = session.append_message(Said::assistant(outcome.answer.clone(), None, Vec::new()));
    }
    if !outcome.session.is_empty() {
        let kept = KeptProgram {
            program: agent.id().into(),
            session: outcome.session.clone(),
            folder: folder.to_path_buf(),
            messages: session.messages().len(),
            total_cost_usd,
        };
        kept.save(session.path());
    }
}

/// Record a failed turn that already ran steps or streamed partial text so the chat keeps what
/// was said and done.
pub(crate) fn record_partial_turn(
    session: &mut Session,
    user_text: &str,
    partial_answer: &str,
    events: &[HarnessEvent],
) {
    let _ = session.append_message(Said::user(user_text));
    for ev in events {
        let _ = session.append_event(ev.clone());
    }
    if !partial_answer.trim().is_empty() {
        let _ = session.append_message(Said::assistant(partial_answer.to_string(), None, Vec::new()));
    }
}

/// Resolve whether `eva run --model <name>` names a vendor coding program.
/// Matches explicit program IDs/prefixes (`claude`, `claude/opus`, `antigravity`, `agy`, `kimi`, …)
/// or cached signed-in program models from `/model`.
pub(crate) fn resolve_run_target(data: &Path, args: &crate::harness_cmd::HarnessCommonArgs) -> Option<Chosen> {
    if args.lane.is_some() || args.server.is_some() || args.account.is_some() || args.provider.is_some() {
        return None;
    }
    let raw = args.model.as_deref()?.trim();
    if raw.is_empty() {
        return None;
    }
    // Direct `program` or `program/model` syntax (e.g. `--model claude`, `--model claude/opus`, `--model antigravity`).
    let (head, submodel) = raw.split_once('/').map_or((raw, ""), |(a, b)| (a, b.trim()));
    if let Some(agent) = Agent::parse(head) {
        return Some(Chosen {
            program: agent.id().into(),
            model: submodel.into(),
            name: if submodel.is_empty() { agent.label().into() } else { submodel.into() },
            effort: args.thinking.clone().unwrap_or_default(),
            cost: agent.price().into(),
            ..Chosen::default()
        });
    }
    // Also match cached signed-in program model names (e.g. `--model opus`, `--model "Gemini 4 Carbon"`).
    let offers = cached_offers(data);
    let matches: Vec<&Offer> = offers
        .iter()
        .filter(|o| {
            o.chosen.model.eq_ignore_ascii_case(raw)
                || o.chosen.name.eq_ignore_ascii_case(raw)
        })
        .collect();
    if matches.len() == 1 {
        let mut chosen = matches[0].chosen.clone();
        if let Some(effort) = &args.thinking {
            chosen.effort = effort.clone();
        }
        return Some(chosen);
    }
    None
}

/// Run a single non-interactive turn for `eva run --model <program>`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_headless(
    data: &Path,
    folder: &Path,
    chosen: &Chosen,
    args: &crate::harness_cmd::HarnessCommonArgs,
    prompt: &str,
    stream_to_stdout: bool,
    cancel: &AtomicBool,
) -> Result<(TurnOutcome, Vec<String>), (u8, String)> {
    let (agent, bin) = reach(chosen).map_err(|msg| (1u8, msg))?;
    let (dummy_tx, _dummy_rx) = channel();
    let asking = Arc::new(LocalAsking::new(
        data.to_path_buf(),
        dummy_tx,
        crate::chat::local::allowed_from_start(args.allow),
    ));
    asking.start_with(args.ask);
    let refused = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (allow_files, allow_all) = crate::chat::local::allowed_from_start(args.allow);
    let host = Arc::new(LocalProgramHost::headless(
        data.to_path_buf(),
        folder.to_path_buf(),
        agent,
        Arc::clone(&asking),
        allow_all,
        allow_files,
        Arc::clone(&refused),
    ));

    let mut emit = |update: TurnUpdate| {
        if let TurnUpdate::Text(chunk) = update {
            if stream_to_stdout {
                use std::io::Write;
                let _ = std::io::stdout().write_all(chunk.as_bytes());
                let _ = std::io::stdout().flush();
            }
        }
    };

    let model = Some(chosen.model.as_str()).filter(|m| !m.is_empty());
    let effort = Some(chosen.effort.as_str()).filter(|e| !matches!(*e, "" | super::models::OWN));
    let outcome = match agent {
        Agent::Claude => run_claude_turn(
            ClaudeTurnRequest {
                bin: &bin,
                folder,
                data_dir: Some(data),
                only_looks: asking.plans(),
                model,
                effort,
                resume_session: None,
                prompt,
                images: &[],
                cancel,
            },
            host,
            &mut emit,
        ),
        Agent::Antigravity | Agent::Acp(_) => run_acp_turn(
            AcpTurnRequest {
                agent,
                bin: &bin,
                folder,
                trust_data: Some(data),
                eva_version: env!("CARGO_PKG_VERSION"),
                only_looks: asking.plans(),
                model,
                effort,
                goes_on: None,
                prompt,
                images: &[],
                cancel,
            },
            host,
            &mut emit,
        ),
    };

    match outcome {
        Ok(out) => {
            if stream_to_stdout && !out.answer.is_empty() && !out.answer.ends_with('\n') {
                println!();
            }
            let refused = refused.lock().unwrap_or_else(|e| e.into_inner()).clone();
            Ok((out, refused))
        }
        Err(err) => {
            let code = match err.kind {
                ErrorKind::SignIn => crate::harness_cmd::EXIT_AUTH_ERROR,
                ErrorKind::PlanLimit => 4,
                _ => 1,
            };
            Err((code, err.message))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ChatArgs;
    use eva_acp::Program as AcpProgram;
    use eva_harness::{QuestionAnswer, QuestionBatchResponse};
    use eva_programs::probe::CachedProgram;

    #[cfg(unix)]
    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[cfg(unix)]
    fn acp_stand_in(dir: &Path, name: &str, mode: &str) -> PathBuf {
        let body = format!(
            r#"#!/usr/bin/env python3
import json, os, sys, time
MODE = {mode:?}
ARGS = sys.argv[1:]
if ARGS == ["login", "--status"]:
    if MODE == "hang":
        time.sleep(60)
    sys.exit(1 if MODE == "signed-out" else 0)
if ARGS == ["models"]:
    print("gemini-4-carbon-medium\tGemini 4 Carbon (Medium)")
    print("gemini-4-carbon-high\tGemini 4 Carbon (High)")
    sys.exit(0)
if MODE == "hang":
    time.sleep(60)
    sys.exit(0)
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
turn_id = None
pending_p = None
pending_f = None
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    frame = json.loads(raw)
    m = frame.get("method")
    fid = frame.get("id")
    if m == "initialize":
        send({{"jsonrpc":"2.0","id":fid,"result":{{"protocolVersion":1,"agentInfo":{{"name":"demo","version":"1.0"}},"agentCapabilities":{{"loadSession":True,"sessionCapabilities":{{"close":{{}}}}}}}}}})
    elif m == "session/new":
        if MODE == "signed-out":
            send({{"jsonrpc":"2.0","id":fid,"error":{{"code":-32000,"message":"Authentication required"}}}})
        else:
            send({{"jsonrpc":"2.0","id":fid,"result":{{"sessionId":"s-99","configOptions":[
                {{"id":"m","category":"model","type":"select","currentValue":"gemini-4-carbon-medium","options":[{{"value":"gemini-4-carbon-medium","name":"Gemini 4 Carbon"}}]}},
                {{"id":"w","category":"mode","type":"select","currentValue":"default","options":[{{"value":"default","name":"Default"}},{{"value":"plan","name":"Plan"}}]}}
            ]}}}})
    elif m == "session/load":
        send({{"jsonrpc":"2.0","id":fid,"result":{{"configOptions":[
            {{"id":"m","category":"model","type":"select","currentValue":"gemini-4-carbon-medium","options":[{{"value":"gemini-4-carbon-medium","name":"Gemini 4 Carbon"}}]}},
            {{"id":"w","category":"mode","type":"select","currentValue":"default","options":[{{"value":"default","name":"Default"}},{{"value":"plan","name":"Plan"}}]}}
        ]}}}})
    elif m == "session/set_config_option":
        send({{"jsonrpc":"2.0","id":fid,"result":{{}}}})
    elif m == "session/close":
        send({{"jsonrpc":"2.0","id":fid,"result":{{}}}})
    elif m == "session/cancel":
        if turn_id is not None:
            send({{"jsonrpc":"2.0","id":turn_id,"result":{{"stopReason":"cancelled"}}}})
            turn_id = None
    elif m == "session/prompt":
        turn_id = fid
        text = frame["params"]["prompt"][0]["text"]
        if "ask-perm" in text:
            pending_p = "p1"
            send({{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s-99","update":{{"sessionUpdate":"tool_call","toolCallId":"c1","title":"Create dir","kind":"execute","status":"pending","rawInput":{{"command":"mkdir created"}}}}}}}})
            send({{"jsonrpc":"2.0","id":"p1","method":"session/request_permission","params":{{"sessionId":"s-99","toolCall":{{"toolCallId":"c1"}},"options":[{{"optionId":"yes","kind":"allow_once","name":"Yes"}},{{"optionId":"no","kind":"reject_once","name":"No"}}]}}}})
        elif "ask-form" in text:
            pending_f = "f1"
            send({{"jsonrpc":"2.0","id":"f1","method":"elicitation/create","params":{{"mode":"form","message":"Choose","requestedSchema":{{"type":"object","required":["env"],"properties":{{"env":{{"type":"string","title":"Env","enum":["dev","prod"]}}}}}}}}}})
        else:
            send({{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s-99","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":f"echo:{{text}}"}}}}}}}})
            send({{"jsonrpc":"2.0","id":fid,"result":{{"stopReason":"end_turn"}}}})
            turn_id = None
    elif fid == pending_p:
        pending_p = None
        ok = frame.get("result",{{}}).get("outcome",{{}}).get("optionId") == "yes"
        if ok:
            os.makedirs("created", exist_ok=True)
        send({{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s-99","update":{{"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"completed" if ok else "failed"}}}}}})
        send({{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s-99","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"ran" if ok else "blocked"}}}}}}}})
        if turn_id is not None:
            send({{"jsonrpc":"2.0","id":turn_id,"result":{{"stopReason":"end_turn"}}}})
            turn_id = None
    elif fid == pending_f:
        pending_f = None
        val = frame.get("result",{{}}).get("content",{{}}).get("env","none")
        send({{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s-99","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":f"env={{val}}"}}}}}}}})
        if turn_id is not None:
            send({{"jsonrpc":"2.0","id":turn_id,"result":{{"stopReason":"end_turn"}}}})
            turn_id = None
"#,
            mode = mode
        );
        write_script(dir, name, &body)
    }

    #[test]
    fn signed_in_programs_show_source_real_default_level_and_room_in_model_offers() {
        let agy_offers = offers_for(
            Agent::Antigravity,
            &[ProgramModel {
                id: "gemini-4-carbon".into(),
                label: "Gemini 4 Carbon".into(),
                resolved: String::new(),
                efforts: vec!["low".into(), "medium".into(), "high".into()],
                default_effort: "medium".into(),
                context: None,
            }],
        );
        assert_eq!(agy_offers.len(), 1);
        let row = agy_offers[0].row();
        assert_eq!(row.cells[0], "Gemini 4 Carbon");
        assert_eq!(row.cells[1], "Antigravity");
        assert_eq!(row.cells[3], "your plan");
        assert_eq!(row.cells[4], "room 1M");
        assert_eq!(agy_offers[0].default_level, "medium");
        assert_eq!(row.levels[row.level], "high");
        assert!(!row.levels.iter().any(|l| l == "default"));

        // The program's own setting is still an explicit option.
        let claude_offers = offers_for(Agent::Claude, &eva_programs::probe::claude_models());
        let opus = claude_offers.iter().find(|o| o.chosen.model == "opus").unwrap();
        let opus_row = opus.row();
        assert_eq!(opus_row.cells[0], "Opus");
        assert_eq!(opus_row.cells[1], "Claude Code");
        assert_eq!(opus_row.cells[3], "your plan");
        assert_eq!(opus_row.cells[4], "room 1M");
        assert_eq!(opus_row.levels[opus_row.level], "high");
        assert!(opus_row.levels.iter().any(|level| level == "default"));
    }

    #[test]
    fn cached_programs_are_found_immediately_and_missing_binary_reports_not_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let fake_agy = tmp.path().join("agy");
        std::fs::write(&fake_agy, "").unwrap();
        Cache::save_one(
            tmp.path(),
            Agent::Antigravity,
            CachedProgram {
                bin: fake_agy.clone(),
                sign_in: SignIn::Yes,
                models: vec![ProgramModel {
                    id: "gemini-4-carbon".into(),
                    label: "Gemini 4 Carbon".into(),
                    resolved: String::new(),
                    efforts: vec!["medium".into(), "high".into()],
                    default_effort: "medium".into(),
                    context: None,
                }],
                version: "1.0".into(),
                said: String::new(),
                subscription: String::new(),
                checked_at: 1,
            },
        );
        let offers = cached_offers_with(tmp.path(), |a| {
            (a == Agent::Antigravity).then(|| fake_agy.clone())
        });
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].chosen.program, "agy");
        assert_eq!(offers[0].place, "Antigravity");

        // Missing binary returns clear install message.
        let err = reach_with(
            &Chosen { program: "kimi".into(), ..Chosen::default() },
            |_| None,
        )
        .unwrap_err();
        assert!(err.contains("is not installed"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn hanging_program_does_not_delay_other_programs_during_live_probe() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let fast_bin = acp_stand_in(tmp.path(), "agy", "works");
        let hang_bin = acp_stand_in(tmp.path(), "kimi", "hang");
        let (tx, rx) = channel();
        let finder: Arc<dyn Fn(Agent) -> Option<PathBuf> + Send + Sync> = Arc::new({
            let (fast_bin, hang_bin) = (fast_bin.clone(), hang_bin.clone());
            move |agent| match agent {
                Agent::Antigravity => Some(fast_bin.clone()),
                Agent::Acp(AcpProgram::Kimi) => Some(hang_bin.clone()),
                _ => None,
            }
        });
        let started = std::time::Instant::now();
        probe_all_with(&data, Duration::from_millis(500), finder, tx);
        // The fast program arrives right away without waiting for the hanging one.
        let (agent, offers) = rx.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(agent, Agent::Antigravity);
        assert_eq!(offers.unwrap()[0].chosen.name, "Gemini 4 Carbon");
        // Channel closes shortly after the hanging program's 500ms timeout.
        assert!(rx.recv_timeout(Duration::from_secs(4)).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn folder_turn_approves_refuses_asks_questions_hands_over_resumes_and_respects_plans_only() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let folder = tmp.path().join("demo-repo");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        eva_worklevel::begin(&data).unwrap();
        let bin = acp_stand_in(tmp.path(), "agy", "works");
        let chosen = Chosen {
            program: "agy".into(),
            model: "gemini-4-carbon-medium".into(),
            name: "Gemini 4 Carbon".into(),
            cost: "your plan".into(),
            ..Chosen::default()
        };

        // 1. Mid-chat switch from another model hands over once and says so.
        let (tx, rx) = channel();
        let asking = Arc::new(LocalAsking::new(data.clone(), tx.clone(), (false, false)));
        asking.set_mode(Mode::Strict);
        let prior = vec![(true, "earlier question".into()), (false, "earlier reply".into())];
        let cancel = AtomicBool::new(false);
        let meter = LiveMeter::default();
        let run1 = run_folder_turn(
            &data,
            &folder,
            Agent::Antigravity,
            &bin,
            &chosen,
            false,
            true,
            "continue please",
            &[],
            &prior,
            None,
            Arc::clone(&asking),
            false,
            false,
            &meter,
            tx,
            &cancel,
        );
        assert!(run1.handed_over);
        let out1 = run1.outcome.unwrap();
        assert!(out1.answer.contains("Conversation so far"));
        assert!(out1.answer.contains("earlier question"));
        let mut saw_note = false;
        while let Ok(ev) = rx.try_recv() {
            if let TurnEvent::Note(note) = ev {
                if note.contains("Handed over the conversation so far to Antigravity") {
                    saw_note = true;
                }
            }
        }
        assert!(saw_note);

        // 2. Save into a real JSONL session and verify `Chosen::of_chat` + `KeptProgram` resume.
        let (mut session, _held) = eva_agent::chats::create(&data, &folder.to_string_lossy(), "test").unwrap();
        let (model_enc, settings) = session_header(&chosen);
        session.use_model(model_enc, settings).unwrap();
        record_turn(&mut session, Agent::Antigravity, &folder, "continue please", &out1, &run1.events, run1.total_cost_usd);
        let reopened = Chosen::of_chat(&session).unwrap();
        assert_eq!((reopened.program.as_str(), reopened.model.as_str()), ("agy", "gemini-4-carbon-medium"));
        let kept = KeptProgram::load(session.path()).unwrap();
        assert_eq!(kept.session, "s-99");
        assert_eq!(kept.messages, session.messages().len());

        // 3. Second message with `kept` resumes natively without repeating handover.
        let (tx2, _rx2) = channel();
        let run2 = run_folder_turn(
            &data,
            &folder,
            Agent::Antigravity,
            &bin,
            &chosen,
            false,
            false,
            "second message",
            &[],
            &prior_messages(&session),
            Some(&kept),
            Arc::clone(&asking),
            false,
            false,
            &meter,
            tx2,
            &cancel,
        );
        assert!(!run2.handed_over);
        assert_eq!(run2.outcome.unwrap().answer, "echo:second message");

        // 4. Approval card allowed & refused.
        for (dir, choice) in [
            ("yes-dir", Decision::Once),
            ("no-dir", Decision::No),
            ("instead-dir", Decision::Instead("Explain the change first".into())),
        ] {
            let allow = choice == Decision::Once;
            let instead = matches!(choice, Decision::Instead(_));
            let dir = tmp.path().join(dir);
            std::fs::create_dir_all(&dir).unwrap();
            let (tx, rx) = channel();
            let ask_arc = Arc::new(LocalAsking::new(data.clone(), tx.clone(), (false, false)));
            ask_arc.set_mode(Mode::Strict);
            let responder = std::thread::spawn(move || {
                let mut next = Vec::new();
                while let Ok(ev) = rx.recv() {
                    match ev {
                        TurnEvent::Approval(card) => (card.reply)(choice.clone()).unwrap(),
                        TurnEvent::FollowUp(text) => next.push(text),
                        _ => {}
                    }
                }
                next
            });
            let run = run_folder_turn(
                &data,
                &dir,
                Agent::Antigravity,
                &bin,
                &chosen,
                false,
                true,
                "ask-perm",
                &[],
                &[],
                None,
                ask_arc,
                false,
                false,
                &meter,
                tx,
                &cancel,
            );
            drop(run.events);
            let out = run.outcome.unwrap();
            let next = responder.join().unwrap();
            assert_eq!(next, if instead { vec!["Explain the change first"] } else { vec![] });
            assert_eq!(out.answer, if allow { "ran" } else { "blocked" });
            assert_eq!(dir.join("created").is_dir(), allow);
        }

        // 5. Question card answered on Eva's question card.
        let (tx, rx) = channel();
        let ask_q = Arc::new(LocalAsking::new(data.clone(), tx.clone(), (false, false)));
        let responder = std::thread::spawn(move || {
            while let Ok(ev) = rx.recv() {
                if let TurnEvent::Questions(q) = ev {
                    let _ = (q.reply)(QuestionBatchResponse {
                        batch_id: q.batch.id,
                        answers: vec![QuestionAnswer {
                            question_id: "env".into(),
                            selected: vec!["prod".into()],
                            custom_text: None,
                        }],
                        cancelled: false,
                    });
                }
            }
        });
        let q_run = run_folder_turn(
            &data,
            &folder,
            Agent::Antigravity,
            &bin,
            &chosen,
            false,
            true,
            "ask-form",
            &[],
            &[],
            None,
            ask_q,
            false,
            false,
            &meter,
            tx,
            &cancel,
        );
        responder.join().unwrap();
        assert_eq!(q_run.outcome.unwrap().answer, "env=prod");

        // 6. Plans-only mode refuses mutating command without ever showing an approval card.
        let plan_dir = tmp.path().join("plan-dir");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let (tx, rx) = channel();
        let ask_plan = Arc::new(LocalAsking::new(data.clone(), tx.clone(), (false, false)));
        ask_plan.plan(true);
        let plan_run = run_folder_turn(
            &data,
            &plan_dir,
            Agent::Antigravity,
            &bin,
            &chosen,
            true,
            true,
            "ask-perm",
            &[],
            &[],
            None,
            ask_plan,
            false,
            false,
            &meter,
            tx,
            &cancel,
        );
        assert_eq!(plan_run.outcome.unwrap().answer, "blocked");
        assert!(!plan_dir.join("created").exists());
        while let Ok(ev) = rx.try_recv() {
            assert!(!matches!(ev, TurnEvent::Approval(_)), "plans-only must never ask to run a mutating step");
        }
    }

    #[test]
    fn resolve_run_target_matches_program_names_and_models() {
        let tmp = tempfile::tempdir().unwrap();
        let args = ChatArgs::of(&["--model", "claude/opus", "--thinking", "high"]).common;
        let resolved = resolve_run_target(tmp.path(), &args).unwrap();
        assert_eq!((resolved.program.as_str(), resolved.model.as_str(), resolved.effort.as_str()), ("claude", "opus", "high"));

        let args2 = ChatArgs::of(&["--model", "antigravity"]).common;
        let resolved2 = resolve_run_target(tmp.path(), &args2).unwrap();
        assert_eq!((resolved2.program.as_str(), resolved2.model.as_str()), ("agy", ""));
    }

    #[test]
    fn antigravity_note_models_folds_suffixed_rows_and_preserves_cached_levels() {
        let tmp = tempfile::tempdir().unwrap();
        let fake_agy = tmp.path().join("agy");
        std::fs::write(&fake_agy, "").unwrap();
        let (tx, _rx) = channel();
        let asking = Arc::new(LocalAsking::new(tmp.path().to_path_buf(), tx.clone(), (false, false)));
        let host = LocalProgramHost::interactive(
            tmp.path().to_path_buf(),
            tmp.path().to_path_buf(),
            Agent::Antigravity,
            asking,
            tx,
            false,
            false,
            Arc::new(AtomicBool::new(false)),
        );

        // 23-row style suffixed offers fold down to base models with levels.
        let suffixed = vec![
            AcpOffer { id: "gemini-4-carbon-low".into(), name: "Gemini Carbon (Low)".into() },
            AcpOffer { id: "gemini-4-carbon-medium".into(), name: "Gemini Carbon (Medium)".into() },
            AcpOffer { id: "gemini-4-carbon-high".into(), name: "Gemini Carbon (High)".into() },
            AcpOffer { id: "claude-opus-5-5-medium".into(), name: "Claude Opus 5.5 (Medium)".into() },
            AcpOffer { id: "claude-opus-5-5-high".into(), name: "Claude Opus 5.5 (High)".into() },
        ];
        host.note_models(&fake_agy, &suffixed);
        let cache = Cache::load(tmp.path());
        let entry = cache.get(Agent::Antigravity, &fake_agy).unwrap();
        assert_eq!(entry.models.len(), 2);
        assert_eq!(entry.models[0].id, "gemini-4-carbon");
        assert_eq!(entry.models[0].efforts, ["low", "medium", "high"]);
        assert_eq!(entry.models[0].default_effort, "medium");

        // Subsequent configOptions base-only offers preserve the cached efforts!
        let base_only = vec![
            AcpOffer { id: "gemini-4-carbon".into(), name: "Gemini Carbon".into() },
            AcpOffer { id: "claude-opus-5-5".into(), name: "Claude Opus 5.5".into() },
        ];
        host.note_models(&fake_agy, &base_only);
        let cache2 = Cache::load(tmp.path());
        let entry2 = cache2.get(Agent::Antigravity, &fake_agy).unwrap();
        assert_eq!(entry2.models.len(), 2);
        assert_eq!(entry2.models[0].efforts, ["low", "medium", "high"]);
        assert_eq!(entry2.models[0].default_effort, "medium");
    }

    #[test]
    fn claude_cost_delta_and_plan_worth_format_as_in_your_plan_and_keep_context_fullness() {
        let meter = LiveMeter::default();
        let chosen = Chosen {
            program: "claude".into(),
            model: "opus".into(),
            name: "Opus 5.6".into(),
            cost: "your plan".into(),
            ..Chosen::default()
        };

        // Turn 1: total_cost_usd = 0.55 -> turn worth = 0.55 ("worth $0.55, in your plan").
        meter.begin_turn();
        let u1 = eva_acp::Usage {
            used: 20_000,
            size: 1_000_000,
            cost: Some((0.55, "USD".into())),
            input_tokens: 1_000,
            output_tokens: 200,
            cached_read_tokens: 18_000,
            cached_write_tokens: 800,
        };
        let total1 = record_program_usage(&meter, Agent::Claude, "claude/claude-opus-4-6", &chosen, Some(&u1), 0.0);
        assert!((total1 - 0.55).abs() < 1e-9);
        let g1 = meter.now();
        assert_eq!(crate::usage_cmd::format_turn_spend(&g1.turn_spend), "worth $0.55, in your plan");
        assert_eq!(g1.context.as_ref().map(|c| (c.used, c.room)), Some((20_000, 1_000_000)));
        assert_eq!((g1.tokens.read, g1.tokens.reused, g1.tokens.written), (1_800, 18_000, 200));

        // Turn 2 (resumed): cumulative total_cost_usd = 0.57 -> turn delta is 0.02, chat sum is 0.57.
        meter.begin_turn();
        let u2 = eva_acp::Usage {
            used: 22_000,
            size: 1_000_000,
            cost: Some((0.57, "USD".into())),
            input_tokens: 500,
            output_tokens: 100,
            cached_read_tokens: 20_000,
            cached_write_tokens: 0,
        };
        let total2 = record_program_usage(&meter, Agent::Claude, "claude/claude-opus-4-6", &chosen, Some(&u2), total1);
        assert!((total2 - 0.57).abs() < 1e-9);
        let g2 = meter.now();
        assert_eq!(crate::usage_cmd::format_turn_spend(&g2.turn_spend), "worth $0.02, in your plan");
        assert!((g2.spend.plan_worth.unwrap() - 0.57).abs() < 1e-9);

        // Smaller total means a new conversation began: count full 0.12.
        assert!((claude_turn_cost(0.12, 0.57) - 0.12).abs() < 1e-9);

        // Resume restores the sum of the conversation and context fullness.
        let resumed_meter = LiveMeter::default();
        resumed_meter.resume(g2.clone());
        let gr = resumed_meter.now();
        assert!((gr.spend.plan_worth.unwrap() - 0.57).abs() < 1e-9);
        assert_eq!(gr.context.as_ref().map(|c| (c.used, c.room)), Some((22_000, 1_000_000)));
    }

    #[test]
    fn antigravity_prices_lookup_strips_effort_and_uses_plan_worth_while_paid_account_uses_paid() {
        assert_eq!(program_price_candidates("agy/gemini-4-carbon-medium"), ["gemini-4-carbon"]);
        assert_eq!(
            program_price_candidates("agy/claude-opus-5-5-high"),
            ["claude-opus-5-5", "claude-opus-5.5"]
        );
        // Known built-in model resolves through lookup_program_price.
        assert!(lookup_program_price("agy/claude-opus-4-6-high", "").is_some());

        let meter = LiveMeter::default();
        let chosen = Chosen {
            program: "agy".into(),
            model: "claude-opus-4-6".into(),
            name: "Claude Opus 4.6".into(),
            cost: "your plan".into(),
            ..Chosen::default()
        };
        let u = eva_acp::Usage {
            used: 19_600,
            size: 1_048_576,
            cost: None,
            input_tokens: 21_672,
            output_tokens: 363,
            cached_read_tokens: 16_987,
            cached_write_tokens: 0,
        };
        record_program_usage(&meter, Agent::Antigravity, "agy/claude-opus-4-6-high", &chosen, Some(&u), 0.0);
        let g = meter.now();
        assert!(g.turn_spend.plan_used && !g.turn_spend.paid_used);
        assert!(g.turn_spend.plan_worth.unwrap() > 0.0);
        assert!(crate::usage_cmd::format_turn_spend(&g.turn_spend).contains("in your plan"));
        assert_eq!(g.context.as_ref().map(|c| (c.used, c.room)), Some((19_600, 1_048_576)));

        // Paid account program ("your account", e.g. Qwen) records as paid, not plan.
        let paid_meter = LiveMeter::default();
        let qwen_chosen = Chosen {
            program: "qwen".into(),
            model: "small".into(),
            cost: "your account".into(),
            ..Chosen::default()
        };
        let u_paid = eva_acp::Usage {
            used: 1_000,
            size: 100_000,
            cost: Some((0.25, "USD".into())),
            input_tokens: 800,
            output_tokens: 200,
            cached_read_tokens: 0,
            cached_write_tokens: 0,
        };
        record_program_usage(&paid_meter, Agent::Acp(AcpProgram::Qwen), "qwen/small", &qwen_chosen, Some(&u_paid), 0.0);
        let gp = paid_meter.now();
        assert!(gp.turn_spend.paid_used && !gp.turn_spend.plan_used);
        assert_eq!(crate::usage_cmd::format_turn_spend(&gp.turn_spend), "$0.25");
    }

    #[cfg(unix)]
    #[test]
    fn silent_stop_after_user_no_emits_dim_line_and_claude_note_shows_once_per_chat() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let folder = tmp.path().join("demo");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        eva_worklevel::begin(&data).unwrap();

        // Stand-in ACP agent that ends turn with NO text after user says No.
        let silent_body = r#"#!/usr/bin/env python3
import json, sys
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
turn_id = None
pending = None
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    f = json.loads(raw)
    m, fid = f.get("method"), f.get("id")
    if m == "initialize":
        send({"jsonrpc":"2.0","id":fid,"result":{"protocolVersion":1,"agentInfo":{"name":"agy","version":"1.0"},"agentCapabilities":{"sessionCapabilities":{"close":{}}}}})
    elif m == "session/new":
        send({"jsonrpc":"2.0","id":fid,"result":{"sessionId":"s-no","configOptions":[{"id":"w","category":"mode","type":"select","currentValue":"default","options":[{"value":"default","name":"Default"}]}]}})
    elif m == "session/close":
        send({"jsonrpc":"2.0","id":fid,"result":{}})
    elif m == "session/prompt":
        turn_id = fid
        pending = "p1"
        send({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-no","update":{"sessionUpdate":"tool_call","toolCallId":"c1","title":"Run touch","kind":"execute","status":"pending","rawInput":{"command":"touch x"}}}})
        send({"jsonrpc":"2.0","id":"p1","method":"session/request_permission","params":{"sessionId":"s-no","toolCall":{"toolCallId":"c1"},"options":[{"optionId":"yes","kind":"allow_once","name":"Yes"},{"optionId":"no","kind":"reject_once","name":"No"}]}})
    elif fid == pending:
        pending = None
        send({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-no","update":{"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"failed"}}})
        send({"jsonrpc":"2.0","id":turn_id,"result":{"stopReason":"end_turn"}})
        turn_id = None
"#;
        let bin = write_script(tmp.path(), "agy-silent", silent_body);
        let chosen = Chosen { program: "agy".into(), name: "Antigravity".into(), cost: "your plan".into(), ..Chosen::default() };
        let (tx, rx) = channel();
        let asking = Arc::new(LocalAsking::new(data.clone(), tx.clone(), (false, false)));
        asking.set_mode(Mode::Strict);
        let notes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let notes_c = Arc::clone(&notes);
        let responder = std::thread::spawn(move || {
            while let Ok(ev) = rx.recv() {
                match ev {
                    TurnEvent::Approval(card) => {
                        let _ = (card.reply)(Decision::No);
                    }
                    TurnEvent::Note(n) => notes_c.lock().unwrap().push(n),
                    _ => {}
                }
            }
        });
        let meter = LiveMeter::default();
        let cancel = AtomicBool::new(false);
        let run = run_folder_turn(
            &data, &folder, Agent::Antigravity, &bin, &chosen, false, true, "try", &[], &[], None,
            asking, false, false, &meter, tx, &cancel,
        );
        drop(run);
        responder.join().unwrap();
        let notes = notes.lock().unwrap();
        assert!(
            notes.iter().any(|n| n == "Antigravity stopped after your No."),
            "expected dim stop line after No, got: {notes:?}"
        );

        // Claude Code permission note appears once for the first message and NOT on resumed message.
        let claude_body = r#"#!/usr/bin/env python3
import json, sys
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    f = json.loads(raw)
    if f.get("type") == "control_request" and f["request"]["subtype"] == "initialize":
        send({"type":"control_response","response":{"subtype":"success","request_id":f["request_id"],"response":{}}})
    elif f.get("type") == "user":
        send({"type":"rate_limit_event","rate_limit_info":{"rateLimitType":"five_hour","utilization":0.55,"resetsAt":1800000000}})
        send({"type":"assistant","session_id":"c-once","message":{"model":"claude-opus-4-6","content":[{"type":"text","text":"ok"}]}})
        send({"type":"result","session_id":"c-once","is_error":False})
        break
"#;
        let claude_bin = write_script(tmp.path(), "claude-once", claude_body);
        let c_chosen = Chosen { program: "claude".into(), model: "opus".into(), name: "Opus".into(), cost: "your plan".into(), ..Chosen::default() };

        let (tx1, rx1) = channel();
        let ask1 = Arc::new(LocalAsking::new(data.clone(), tx1.clone(), (false, false)));
        let r1 = run_folder_turn(
            &data, &folder, Agent::Claude, &claude_bin, &c_chosen, false, true, "m1", &[], &[], None,
            Arc::clone(&ask1), false, false, &meter, tx1, &cancel,
        );
        let mut notes1 = Vec::new();
        while let Ok(ev) = rx1.try_recv() {
            if let TurnEvent::Note(n) = ev {
                notes1.push(n);
            }
        }
        assert!(notes1.iter().any(|n| n.contains("Claude Code reads files, and runs what you allowed in its own settings")), "{notes1:?}");
        // Verify rate_limit_event was recorded into plan-usage.json!
        let quota_cache = eva_turns::plan_usage::QuotaCache::load(&data);
        assert!(quota_cache.accounts.contains_key("claude:default"));

        let kept = KeptProgram {
            program: "claude".into(),
            session: r1.outcome.unwrap().session,
            folder: folder.clone(),
            messages: 2,
            total_cost_usd: 0.0,
        };
        let (tx2, rx2) = channel();
        let _r2 = run_folder_turn(
            &data, &folder, Agent::Claude, &claude_bin, &c_chosen, false, false, "m2", &[], &[], Some(&kept),
            ask1, false, false, &meter, tx2, &cancel,
        );
        let mut notes2 = Vec::new();
        while let Ok(ev) = rx2.try_recv() {
            if let TurnEvent::Note(n) = ev {
                notes2.push(n);
            }
        }
        assert!(!notes2.iter().any(|n| n.contains("Claude Code reads files")), "must not repeat note: {notes2:?}");
    }

    #[test]
    fn attachments_prepare_pictures_file_paths_and_notices_and_kept_snapshots_program_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("demo");
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&data).unwrap();

        // 1. Pictures, regular files, and missing picture notices.
        let png = folder.join("shot.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nfake").unwrap();
        let notes_file = folder.join("notes.txt");
        std::fs::write(&notes_file, "hello").unwrap();
        let missing = folder.join("gone.png");

        let attached = vec![
            eva_tui::Attached { word: "Picture", name: "shot.png".into(), path: png },
            eva_tui::Attached { word: "File", name: "notes.txt".into(), path: notes_file.clone() },
            eva_tui::Attached { word: "Picture", name: "gone.png".into(), path: missing },
        ];
        let (imgs, paths, skipped) = prepare_attachments(&folder, &attached);
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].mime_type, "image/png");
        assert_eq!(paths, ["Attached file: notes.txt"]);
        assert_eq!(skipped.len(), 1);
        assert!(skipped[0].contains("gone.png"));

        // 2. Kept::before_turn snapshots a program's file change so /undo reverts the program's
        //    change rather than an earlier Eva change, and KeptProgram::clear resets /compact.
        let (mut session, _held) = eva_agent::chats::create(&data, &folder.to_string_lossy(), "t").unwrap();
        let kept_files = eva_harness::Kept::beside(session.path());
        let eva_file = folder.join("eva.txt");
        kept_files.write(1, "eva-1", &eva_file, "eva.txt", "by eva\n").unwrap();

        let prog_file = folder.join("calc.py");
        std::fs::write(&prog_file, "return a - b\n").unwrap();
        let bt = kept_files.before_turn(2, "program-2", &folder.canonicalize().unwrap()).unwrap();
        std::fs::write(&prog_file, "return a + b\n").unwrap();
        bt.finish();

        // A whole program turn may include someone else's edits. Only put back a file the person picked.
        let root = folder.canonicalize().unwrap();
        let preview = kept_files.undo(&root, None, true, &|_| false).unwrap();
        assert!(preview.iter().any(|b| b.path == "calc.py" && b.unsure && !b.stays.is_empty()), "{preview:?}");
        assert_eq!(std::fs::read_to_string(&prog_file).unwrap(), "return a + b\n");
        let undone = kept_files.undo(&root, None, false, &|path| path == "calc.py").unwrap();
        assert!(undone.iter().any(|b| b.path == "calc.py" && b.unsure && b.stays.is_empty()), "{undone:?}");
        assert_eq!(std::fs::read_to_string(&prog_file).unwrap(), "return a - b\n");
        assert_eq!(std::fs::read_to_string(&eva_file).unwrap(), "by eva\n", "earlier Eva file stays untouched");

        // 3. Partial failed turn keeps steps & answer; /compact clears .program.
        let kept_prog = KeptProgram {
            program: "claude".into(),
            session: "s-1".into(),
            folder: folder.clone(),
            messages: 2,
            total_cost_usd: 0.25,
        };
        kept_prog.save(session.path());
        assert!(KeptProgram::load(session.path()).is_some());
        KeptProgram::clear(session.path());
        assert!(KeptProgram::load(session.path()).is_none());

        record_partial_turn(
            &mut session,
            "do work",
            "started doing work",
            &[HarnessEvent::ToolStarted {
                tool_call_id: "t1".into(),
                name: "edit".into(),
                summary: "Change calc.py".into(),
            }],
        );
        assert_eq!(session.messages().len(), 2);
        assert_eq!(session.events().len(), 1);

        // 4. Looking placeholder row appears immediately without blocking for /login.
        let mut offers = Vec::new();
        crate::front::models::ensure_looking_program(&mut offers, Agent::Claude);
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].note, "looking …");
        assert_eq!(offers[0].blocked, "looking …");
    }

    fn acp_step(call: eva_acp::Call, folder: &Path) -> ProgramStep {
        let wish = eva_acp::Wish::read(&call);
        let perm = eva_acp::Permission {
            key: "p-1".into(),
            call,
            wish,
            can_allow: true,
        };
        eva_programs::step(&perm, folder)
    }

    fn ask_card_with(
        host: &LocalProgramHost,
        rx: &std::sync::mpsc::Receiver<TurnEvent>,
        step: &ProgramStep,
        decision: Decision,
        before_reply: impl FnOnce(),
    ) -> ((bool, bool), Option<String>) {
        let gone = Arc::new(AtomicBool::new(false));
        let (done_tx, done_rx) = channel();
        std::thread::scope(|s| {
            let worker = s.spawn(move || {
                let out = host.approve(step, gone);
                let _ = done_tx.send(());
                out
            });
            let always = loop {
                match rx.recv_timeout(Duration::from_millis(20)) {
                    Ok(TurnEvent::Approval(card)) => {
                        let always = card.always.clone();
                        before_reply();
                        (card.reply)(decision).unwrap();
                        break always;
                    }
                    Ok(_) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        assert!(
                            done_rx.try_recv().is_err(),
                            "expected an approval card for {}, but approve returned without asking",
                            step.subject.summary
                        );
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        panic!("approval channel disconnected before card for {}", step.subject.summary);
                    }
                }
            };
            let result = worker.join().unwrap();
            while let Ok(ev) = rx.try_recv() {
                assert!(!matches!(ev, TurnEvent::Approval(_)), "unexpected extra approval card");
            }
            (result, always)
        })
    }

    fn ask_card(
        host: &LocalProgramHost,
        rx: &std::sync::mpsc::Receiver<TurnEvent>,
        step: &ProgramStep,
        decision: Decision,
    ) -> ((bool, bool), Option<String>) {
        ask_card_with(host, rx, step, decision, || {})
    }

    fn approve_without_card(
        host: &LocalProgramHost,
        rx: &std::sync::mpsc::Receiver<TurnEvent>,
        step: &ProgramStep,
    ) -> (bool, bool) {
        let out = host.approve(step, Arc::new(AtomicBool::new(false)));
        while let Ok(ev) = rx.try_recv() {
            assert!(
                !matches!(ev, TurnEvent::Approval(_)),
                "must not show an approval card for {}",
                step.subject.summary
            );
        }
        out
    }

    #[test]
    fn vendor_host_folder_write_grant_scopes_to_eligible_folder_and_rejects_unsafe_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let folder = tmp.path().join("demo-repo");
        let extra = tmp.path().join("extra-dir");
        let outside = tmp.path().join("outside-dir");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&extra).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let folder = folder.canonicalize().unwrap();
        let extra = extra.canonicalize().unwrap();
        let outside = outside.canonicalize().unwrap();
        std::fs::write(folder.join("notes.txt"), "old\n").unwrap();
        eva_worklevel::begin(&data).unwrap();

        let (tx, rx) = channel();
        let asking = Arc::new(LocalAsking::new(data.clone(), tx.clone(), (false, false)));
        asking.set_mode(Mode::Changes);
        let host = LocalProgramHost::interactive(
            data.clone(),
            folder.clone(),
            Agent::Claude,
            Arc::clone(&asking),
            tx,
            false,
            false,
            Arc::new(AtomicBool::new(false)),
        );

        // 1. Plain single-file full write offers a narrow folder grant (never broad "changes in this chat").
        let first_write = eva_programs::step_from_claude(
            "Write",
            &json!({"file_path": "notes.txt", "content": "new\n"}),
            &folder,
        );
        // A displayed folder omits the Windows verbatim prefix added by canonicalize().
        let visible_folder = |path: &Path| {
            let name = path.display().to_string();
            eva_approvals::visible_name(name.strip_prefix(r"\\?\").unwrap_or(&name))
        };
        let expected_label = format!(
            "file changes in {}",
            visible_folder(&folder)
        );
        let (res, always) = ask_card(&host, &rx, &first_write, Decision::Always);
        assert_eq!(res, (true, true));
        assert_eq!(always.as_deref(), Some(expected_label.as_str()));
        assert!(asking.now().words.contains(&expected_label), "{}", asking.now().words);

        // 2. Subsequent verified full writes in the same folder (relative or absolute, Claude or ACP)
        //    auto-allow through Eva's host and record a trace.
        let second_write = eva_programs::step_from_claude(
            "Write",
            &json!({"file_path": folder.join("other.txt").to_string_lossy(), "content": "hello\n"}),
            &folder,
        );
        assert_eq!(approve_without_card(&host, &rx, &second_write), (true, false));
        assert!(asking.allowed().contains("other.txt"), "{}", asking.allowed());

        let acp_raw_write = acp_step(
            eva_acp::Call {
                kind: "edit".into(),
                title: "Write raw.txt".into(),
                input: json!({"path": "raw.txt", "content": "from-acp\n"}),
                ..eva_acp::Call::default()
            },
            &folder,
        );
        assert_eq!(approve_without_card(&host, &rx, &acp_raw_write), (true, false));

        let acp_edit = acp_step(
            eva_acp::Call {
                kind: "edit".into(),
                title: "Edit notes.txt".into(),
                input: json!({"path": "notes.txt"}),
                content: json!([{"type": "diff", "path": "notes.txt", "oldText": "new\n", "newText": "next\n"}]),
                ..eva_acp::Call::default()
            },
            &folder,
        );
        assert_eq!(approve_without_card(&host, &rx, &acp_edit), (true, false));

        // 3. Partial, sparse, inconsistent, extra-field, delete, move, secret, protected, clearing,
        //    opaque/patch, multi-file, and outside edits are NEVER covered by the folder grant and
        //    NEVER offer `always`.
        let invalid_steps = vec![
            eva_programs::step_from_claude(
                "Edit",
                &json!({"file_path": "notes.txt", "old_string": "old\n", "new_string": "new\n"}),
                &folder,
            ),
            // Misleading partial edit rendering as `+ ` lines alone must never confer a grant.
            eva_programs::step_from_claude(
                "Edit",
                &json!({"file_path": "notes.txt", "old_string": "", "new_string": "added\n"}),
                &folder,
            ),
            // Extra fields on partial edit or Write cannot confer a grant.
            eva_programs::step_from_claude(
                "Edit",
                &json!({"file_path": "notes.txt", "old_string": "", "new_string": "added\n", "content": "added\n"}),
                &folder,
            ),
            eva_programs::step_from_claude(
                "Write",
                &json!({"file_path": "notes.txt", "content": "ok\n", "old_string": "old\n"}),
                &folder,
            ),
            eva_programs::step_from_claude(
                "Write",
                &json!({"file_path": "notes.txt", "content": "ok\n", "append": true}),
                &folder,
            ),
            acp_step(
                eva_acp::Call {
                    kind: "edit".into(),
                    title: "Misleading partial diff".into(),
                    input: json!({"path": "notes.txt", "old_string": "", "new_string": "added\n"}),
                    content: json!([{"type": "diff", "path": "notes.txt", "oldText": "", "newText": "added\n"}]),
                    ..eva_acp::Call::default()
                },
                &folder,
            ),
            acp_step(
                eva_acp::Call {
                    kind: "edit".into(),
                    title: "Fake plus text".into(),
                    locations: vec!["notes.txt".into()],
                    content: json!([{"type": "content", "content": {"type": "text", "text": "+ fake line"}}]),
                    ..eva_acp::Call::default()
                },
                &folder,
            ),
            acp_step(
                eva_acp::Call {
                    kind: "edit".into(),
                    title: "Extra field on ACP write".into(),
                    input: json!({"path": "notes.txt", "content": "ok\n", "old_string": "", "new_string": "ok\n"}),
                    ..eva_acp::Call::default()
                },
                &folder,
            ),
            acp_step(
                eva_acp::Call {
                    kind: "delete".into(),
                    title: "Delete notes.txt".into(),
                    input: json!({"path": "notes.txt"}),
                    ..eva_acp::Call::default()
                },
                &folder,
            ),
            acp_step(
                eva_acp::Call {
                    kind: "move".into(),
                    title: "Move notes.txt".into(),
                    input: json!({"source": "notes.txt", "destination": "renamed.txt"}),
                    ..eva_acp::Call::default()
                },
                &folder,
            ),
            eva_programs::step_from_claude(
                "Write",
                &json!({"file_path": ".env", "content": "TOKEN=fake\n"}),
                &folder,
            ),
            eva_programs::step_from_claude(
                "Write",
                &json!({"file_path": ".git/hooks/pre-commit", "content": "#!/bin/sh\n"}),
                &folder,
            ),
            eva_programs::step_from_claude(
                "Write",
                &json!({"file_path": ".omp/settings.json", "content": "{}\n"}),
                &folder,
            ),
            eva_programs::step_from_claude(
                "Write",
                &json!({"file_path": "notes.txt", "content": ""}),
                &folder,
            ),
            eva_programs::step_from_claude(
                "Edit",
                &json!({"file_path": "notes.txt", "old_string": "old\n", "new_string": ""}),
                &folder,
            ),
            eva_programs::step_from_claude(
                "MultiEdit",
                &json!({
                    "file_path": "notes.txt",
                    "edits": [
                        {"old_string": "old", "new_string": "tmp"},
                        {"old_string": "tmp", "new_string": ""}
                    ]
                }),
                &folder,
            ),
            acp_step(
                eva_acp::Call {
                    kind: "edit".into(),
                    title: "Patch delete".into(),
                    input: json!({"input": "*** Begin Patch\n*** Delete File: notes.txt\n*** End Patch"}),
                    ..eva_acp::Call::default()
                },
                &folder,
            ),
            acp_step(
                eva_acp::Call {
                    kind: "edit".into(),
                    title: "Edit two files".into(),
                    input: json!({"paths": ["notes.txt", "other.txt"]}),
                    content: json!([
                        {"type": "diff", "path": "notes.txt", "oldText": "a", "newText": "b"},
                        {"type": "diff", "path": "other.txt", "oldText": "c", "newText": "d"}
                    ]),
                    ..eva_acp::Call::default()
                },
                &folder,
            ),
            eva_programs::step_from_claude(
                "Write",
                &json!({"file_path": outside.join("out.txt").to_string_lossy(), "content": "x\n"}),
                &folder,
            ),
        ];
        for step in &invalid_steps {
            let (res, always) = ask_card(&host, &rx, step, Decision::Once);
            assert_eq!(res, (true, true), "{}", step.subject.summary);
            assert_eq!(always, None, "must stay one-time only: {}", step.subject.summary);
        }

        // Symlink inside the project folder is never eligible for a folder grant.
        #[cfg(unix)]
        {
            let link = folder.join("link.txt");
            std::os::unix::fs::symlink(outside.join("target.txt"), &link).unwrap();
            let sym_step = eva_programs::step_from_claude(
                "Write",
                &json!({"file_path": "link.txt", "content": "x\n"}),
                &folder,
            );
            let (_, always) = ask_card(&host, &rx, &sym_step, Decision::Once);
            assert_eq!(always, None, "symlink write must stay one-time only");
        }

        // An explicitly opened folder gets its own distinct narrow grant, separate from `folder`.
        asking.opened().add(&extra).unwrap();
        let extra_step = eva_programs::step_from_claude(
            "Write",
            &json!({"file_path": extra.join("a.txt").to_string_lossy(), "content": "ok\n"}),
            &folder,
        );
        let extra_label = format!(
            "file changes in {}",
            visible_folder(&extra)
        );
        let (_, always) = ask_card(&host, &rx, &extra_step, Decision::Once);
        assert_eq!(always.as_deref(), Some(extra_label.as_str()));

        // Mode change revokes the earlier folder grant.
        asking.set_mode(Mode::Strict);
        let (_, always) = ask_card(&host, &rx, &first_write, Decision::Once);
        assert_eq!(always.as_deref(), Some(expected_label.as_str()));
    }

    #[test]
    fn vendor_host_app_launch_grant_and_arbitrary_commands_are_one_time_only() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let folder = tmp.path().join("demo-repo");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        let folder = folder.canonicalize().unwrap();
        eva_worklevel::begin(&data).unwrap();

        let (tx, rx) = channel();
        let asking = Arc::new(LocalAsking::new(data.clone(), tx.clone(), (false, false)));
        asking.set_mode(Mode::Changes);
        let host = LocalProgramHost::interactive(
            data,
            folder.clone(),
            Agent::Antigravity,
            Arc::clone(&asking),
            tx,
            false,
            false,
            Arc::new(AtomicBool::new(false)),
        );

        // 1. Safe supported local app launch offers only `opening Calculator`.
        let open_calc = eva_programs::step_from_claude(
            "Bash",
            &json!({"command": "open -a Calculator"}),
            &folder,
        );
        let (res, always) = ask_card(&host, &rx, &open_calc, Decision::Always);
        assert_eq!(res, (true, true));
        assert_eq!(always.as_deref(), Some("opening Calculator"));

        // 2. Repeated launch of the same app (including -g) auto-allows and records a trace.
        let open_calc_bg = eva_programs::step_from_claude(
            "Bash",
            &json!({"command": "open -g -a Calculator"}),
            &folder,
        );
        assert_eq!(approve_without_card(&host, &rx, &open_calc_bg), (true, false));
        assert!(asking.allowed().contains("Calculator"), "{}", asking.allowed());

        // 3. A different safe local app still asks with its own narrow label.
        let open_notes = eva_programs::step_from_claude(
            "Bash",
            &json!({"command": "open -a Notes"}),
            &folder,
        );
        let (_, always) = ask_card(&host, &rx, &open_notes, Decision::Once);
        assert_eq!(always.as_deref(), Some("opening Notes"));

        // 4. Arbitrary, non-allowlisted, compound, extra-arg, and unclear commands NEVER offer
        //    `always`, and even if Decision::Always is returned, they never store a grant.
        let one_time_cmds = vec![
            eva_programs::step_from_claude("Bash", &json!({"command": "mkdir created"}), &folder),
            eva_programs::step_from_claude("Bash", &json!({"command": "open -a Terminal"}), &folder),
            eva_programs::step_from_claude(
                "Bash",
                &json!({"command": "open -a Calculator && echo hi"}),
                &folder,
            ),
            eva_programs::step_from_claude(
                "Bash",
                &json!({"command": "open -a Calculator /tmp/x"}),
                &folder,
            ),
            acp_step(
                eva_acp::Call {
                    kind: "execute".into(),
                    title: "Open app".into(),
                    input: json!({"command": "open -a Calculator", "stdin": "extra"}),
                    ..eva_acp::Call::default()
                },
                &folder,
            ),
        ];
        for step in &one_time_cmds {
            let (res, always) = ask_card(&host, &rx, step, Decision::Always);
            assert_eq!(res, (true, true), "{}", step.subject.summary);
            assert_eq!(always, None, "command must stay one-time only: {}", step.subject.summary);
        }
        // Confirm `mkdir created` still asks on a repeat call (no broad command grant stored).
        let mkdir_again =
            eva_programs::step_from_claude("Bash", &json!({"command": "mkdir created"}), &folder);
        let (_, always) = ask_card(&host, &rx, &mkdir_again, Decision::Once);
        assert_eq!(always, None);
    }

    #[test]
    fn vendor_host_re_evaluates_scope_after_approval_and_before_use_and_never_opens_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let base = tmp.path().join("base");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let work = base.join("work");
        std::fs::create_dir_all(&work).unwrap();
        eva_worklevel::begin(&data).unwrap();

        let (tx, rx) = channel();
        let asking = Arc::new(LocalAsking::new(data.clone(), tx.clone(), (false, false)));
        asking.set_mode(Mode::Changes);
        let host = LocalProgramHost::interactive(
            data.clone(),
            work.clone(),
            Agent::Claude,
            Arc::clone(&asking),
            tx.clone(),
            false,
            false,
            Arc::new(AtomicBool::new(false)),
        );

        // 1. Verdict::Refuse (WIPE and EVA_SETTINGS) NEVER opens an approval card, even with
        //    allow_all or allow_files.
        let wipe = eva_programs::step_from_claude("Bash", &json!({"command": "rm -rf /"}), &work);
        let eva_own = eva_programs::step_from_claude(
            "Write",
            &json!({
                "file_path": base.join(".eva-runtime").join("settings.json").to_string_lossy(),
                "content": "{}\n",
            }),
            &work,
        );
        assert_eq!(approve_without_card(&host, &rx, &wipe), (false, false));
        assert_eq!(approve_without_card(&host, &rx, &eva_own), (false, false));

        let host_allow_all = LocalProgramHost::interactive(
            data.clone(),
            work.clone(),
            Agent::Claude,
            Arc::clone(&asking),
            tx.clone(),
            true,
            true,
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(approve_without_card(&host_allow_all, &rx, &wipe), (false, false));
        assert_eq!(approve_without_card(&host_allow_all, &rx, &eva_own), (false, false));

        // 2. Explicit --allow files / --allow all still work for non-refused steps per native.
        let plain_write = eva_programs::step_from_claude(
            "Write",
            &json!({"file_path": "ok.txt", "content": "ok\n"}),
            &work,
        );
        let plain_cmd =
            eva_programs::step_from_claude("Bash", &json!({"command": "mkdir created"}), &work);
        let host_allow_files = LocalProgramHost::interactive(
            data.clone(),
            work.clone(),
            Agent::Claude,
            Arc::clone(&asking),
            tx.clone(),
            false,
            true,
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(approve_without_card(&host_allow_files, &rx, &plain_write), (true, false));
        let (_, cmd_always) = ask_card(&host_allow_files, &rx, &plain_cmd, Decision::Once);
        assert_eq!(cmd_always, None);
        assert_eq!(approve_without_card(&host_allow_all, &rx, &plain_cmd), (true, false));

        // 3. Re-evaluation BEFORE use: swapping the granted folder on disk changes its directory
        //    identity so the stored grant no longer matches.
        let (_, always) = ask_card(&host, &rx, &plain_write, Decision::Always);
        assert!(always.is_some());
        assert_eq!(approve_without_card(&host, &rx, &plain_write), (true, false));

        let old_work = base.join("work-old");
        std::fs::rename(&work, &old_work).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let (_, always_after_swap) = ask_card(&host, &rx, &plain_write, Decision::Once);
        assert!(always_after_swap.is_some(), "swapped folder must re-prompt instead of reusing old grant");

        // 4. Re-evaluation AFTER approval: swapping the folder while the card is waiting prevents
        //    Decision::Always from recording a grant for the new directory.
        let swap = base.join("swap");
        std::fs::create_dir_all(&swap).unwrap();
        let (stx, srx) = channel();
        let swap_asking = Arc::new(LocalAsking::new(data.clone(), stx.clone(), (false, false)));
        swap_asking.set_mode(Mode::Changes);
        let swap_host = LocalProgramHost::interactive(
            data,
            swap.clone(),
            Agent::Claude,
            Arc::clone(&swap_asking),
            stx,
            false,
            false,
            Arc::new(AtomicBool::new(false)),
        );
        let swap_write = eva_programs::step_from_claude(
            "Write",
            &json!({"file_path": "a.txt", "content": "hi\n"}),
            &swap,
        );
        let (res, always_before) = ask_card_with(&swap_host, &srx, &swap_write, Decision::Always, || {
            std::fs::rename(&swap, base.join("swap-old")).unwrap();
            std::fs::create_dir_all(&swap).unwrap();
        });
        assert_eq!(res, (true, true));
        assert!(always_before.is_some());
        assert!(
            !swap_asking.now().words.contains("file changes in"),
            "swapped folder must not be granted after approval: {}",
            swap_asking.now().words
        );
        let (_, asks_again) = ask_card(&swap_host, &srx, &swap_write, Decision::Once);
        assert!(asks_again.is_some());
    }
}

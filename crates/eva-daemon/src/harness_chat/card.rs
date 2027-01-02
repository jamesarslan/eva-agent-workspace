//! What an approval card in Chat shows next to its title, and whether the mode of the chat answers
//! the question. What runs, asks or is refused is decided in `eva-approvals`.
use super::{AppCard, ApprovalContext, ApprovalPrompt, UiMsg};
use crate::agent_spaces::access::Access;
use crate::asking_off::Scope;
use crate::other_evas::{free, tools};
use crate::shown_change::ShownChange;
use crate::{modes, second_look, secret_values};
use eva_approvals::{decide, reason, Boxes, Kind, Mode, Step, Verdict, ASKS_EACH};
use eva_harness::{ApprovalOutcome, ApprovalRequest};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{atomic::Ordering, Arc};
use std::time::Duration;

pub(super) const ASKS: &str = "This chat asks before every change and command.";

/// Why a step asks for which nothing but the mode speaks.
pub(super) fn asks_in(mode: Mode) -> &'static str {
    match mode {
        Mode::Strict => ASKS,
        Mode::Changes => "In “Ask for changes”, Eva asks before each change and before most commands.",
        Mode::Edits => "In “Accept edits”, Eva asks before commands that are more than looking and testing.",
        _ => "Eva asks before this kind of step.",
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Facts {
    /// The step as it was judged. One that nobody judged always asks.
    pub step: Step,
    /// Whether "Allow everything" may answer the question, as it is first offered.
    pub covered: bool,
    /// Work on another computer where the owner lets Eva work freely, whatever the mode here is.
    pub free: Option<Boxes>,
    /// Why Eva asks, in a sentence.
    pub why: String,
    /// The command as a person would type it.
    pub command: String,
    pub folder: String,
    /// The command as the judge sees it, for one of Eva's own commands.
    pub judged: Option<String>,
    /// The lines a file change takes out and puts in.
    pub change: String,
    /// The same change line by line, when all of it can be said beforehand.
    pub whole_change: Option<ShownChange>,
    pub address: String,
    /// The app, the tool and its values, for a tool of an app.
    pub app: Option<AppCard>,
    /// What the button for yes says when the change lasts, so that "Allow once" would be wrong.
    pub yes: String,
    /// Arguments of a built-in tool for checking the exact file, app or web grant
    /// against the settled step. Never serialized onto the card.
    pub scoped_call: Option<Value>,
    /// Server-owned identity of the listed, checked app reads. Never taken from a request.
    pub plugin_reads: Option<eva_approvals::ScopedGrant>,
}

impl Facts {
    /// `why` is what the card says when nothing about the step itself is special.
    pub(super) fn new(step: Step, why: &str) -> Self {
        Self { step, why: why.into(), ..Self::default() }
    }

    /// A step that is asked about every time, whatever the mode.
    pub(super) fn always(why: &str) -> Self {
        Self::new(Step::default(), why)
    }

    /// For one of Eva's own commands and file changes.
    pub(super) fn of_call(req: &ApprovalRequest, workspace: &Path, step: Step) -> Self {
        let mut facts = Self::new(step, ASKS);
        facts.scoped_call = matches!(req.tool_name.as_str(), "write_file" | "edit_file" | "run_command")
            .then(|| req.arguments.clone());
        match req.tool_name.as_str() {
            "run_command" => {
                facts.command = eva_approvals::command_line(&req.arguments);
                facts.judged = eva_approvals::command_to_judge(&req.tool_name, &req.arguments);
                let inside = req
                    .arguments
                    .get("cwd")
                    .and_then(Value::as_str)
                    .map(|cwd| eva_approvals::visible_name(cwd.trim()))
                    .map(|cwd| cwd.trim_start_matches("./").trim_end_matches('/').to_string())
                    .filter(|cwd| !matches!(cwd.as_str(), "" | "."));
                let path = inside.map_or_else(|| workspace.to_path_buf(), |cwd| workspace.join(cwd));
                facts.folder = eva_approvals::visible_name(&path.display().to_string());
            }
            "edit_file" => {
                let edit = eva_harness::Edit::of(&req.arguments);
                facts.change = eva_approvals::changed_lines(edit.map(|edit| (edit.old_text, edit.new_text)));
            }
            "write_file" => {
                let new = req.arguments.get("content").and_then(Value::as_str).unwrap_or("");
                facts.change = eva_approvals::changed_lines([("", new)]);
            }
            _ => {}
        }
        facts.whole_change = ShownChange::before(&req.tool_name, &req.arguments, workspace, str::to_string);
        facts
    }
}

/// Why a step did not run, for the agent, and the line on the page. Only what the person said no to
/// is told as their no.
pub(super) fn not_run(answer: &ApprovalOutcome, action: &str) -> (String, String) {
    let (why, plain, line) = match answer {
        ApprovalOutcome::NoAnswer(why) => (why.as_deref(), "nobody answered", format!("Skipped {action}: nobody answered")),
        ApprovalOutcome::RefusedByRule(why) => (why.as_deref(), "it is not allowed here", format!("Skipped {action}: not allowed here")),
        ApprovalOutcome::Declined(why) => (why.as_deref(), "the user said no", format!("You said no to: {action}")),
        ApprovalOutcome::Allow => (None, "it did not run", format!("Skipped {action}")),
    };
    let why = why.map(str::trim).filter(|why| !why.is_empty()).unwrap_or(plain);
    (why.trim_end_matches('.').to_string(), line)
}

impl ApprovalContext {
    /// Asks about one step of Eva's own tools, while the clock of the turn stands still.
    pub(super) fn for_steps(self, clock: Arc<super::clock::Clock>, limit: Duration) -> tools::Ask {
        Arc::new(move |req, step| {
            let mut prompt = super::prompt_for_builtin_tool(req, &self.workspace_path, limit, step);
            prompt.facts.free = free::for_step(&self.db, &req.tool_name, &req.arguments);
            clock.pause();
            let answer = self.ask(prompt);
            clock.go_on();
            match answer {
                // The harness says it in its own words.
                ApprovalOutcome::NoAnswer(_) => ApprovalOutcome::NoAnswer(None),
                answer => answer,
            }
        })
    }

    /// Whether work on another computer goes on now without a question.
    pub(super) fn goes_on(self) -> tools::GoesOn {
        Arc::new(move |req, step| {
            let free = free::for_step(&self.db, &req.tool_name, &req.arguments);
            let allowed = !self.lane_read_only.load(Ordering::Relaxed) && decide(self.mode(), step) == Verdict::Run;
            allowed || self.free_there(&Facts { free, ..Facts::new(step.clone(), "") })
        })
    }

    pub(super) fn scope(&self) -> Scope {
        Scope::chat(&self.dot_id, &self.thread_id)
    }

    /// Whether this turn follows the modes: its owner started it at this computer.
    pub(super) fn follows(&self) -> bool {
        self.db.direct_chat && crate::memory::memory_owner(&self.cfg, &self.actor)
    }

    /// "Allow everything", while it counts for this turn.
    fn everything(&self) -> Option<Boxes> {
        self.db.chat_goes_on(&self.dot_id, &self.thread_id).filter(|_| self.follows()
            || self.db.hosted_mode_owner.is_some() && crate::memory::memory_owner(&self.cfg, &self.actor))
    }

    /// The mode chosen for this turn, or meanwhile. A turn without a choice cannot get one.
    fn chosen(&self) -> Access {
        let later = || self.db.chosen_access.of(&self.scope()).filter(|&choice| {
            self.follows() && choice.limited(self.db.direct_chat, self.db.agent.as_ref(), "", self.db.work_level()) == choice
        });
        if self.access == Access::Each { Access::Each } else { later().unwrap_or(self.access) }
    }

    /// The mode that counts for the next step.
    pub(super) fn mode(&self) -> Mode {
        self.everything().map_or_else(|| self.chosen().mode(), Mode::Everything)
    }

    /// Effective mode for narrow scoped grants, clamping to `Strict` whenever the machine level is `Safe`.
    pub(super) fn scoped_mode(&self) -> Mode {
        if self.db.work_level() == eva_worklevel::WorkLevel::Safe {
            Mode::Strict
        } else {
            self.mode()
        }
    }

    /// Remove narrow scoped grants belonging to any other work level or mode of this chat.
    pub(super) fn prune_scoped_for_current_mode(&self) {
        let prefix = super::scoped_allow_prefix(self.db.work_level(), self.scoped_mode());
        let _ = self.db.prune_scoped_chat_session_allows(&self.dot_id, &self.thread_id, &prefix);
    }

    /// The chat's trust mode for a folder Work session, and "Allow everything" when active here.
    pub(super) fn folder_mode(&self) -> (Option<crate::work_sessions::TrustMode>, Option<Boxes>) {
        use crate::work_sessions::TrustMode;
        let trust = match self.chosen() {
            Access::Each => None,
            Access::Strict => Some(TrustMode::Strict),
            Access::Ask => Some(TrustMode::Ask),
            Access::Edits => Some(TrustMode::Edits),
            Access::Smart | Access::Usual | Access::Full => Some(TrustMode::ExperiencedEngineer),
        };
        let everything = self.everything().or_else(|| (self.chosen() == Access::Full).then(Boxes::default));
        (trust, everything)
    }

    /// Whether the person chose to be asked before each page, too.
    pub(super) fn asks_pages(&self) -> bool {
        self.everything().is_none() && self.chosen() == Access::Strict
    }

    /// Whether the only thing to ask about is a file in `/tmp`, and Eva did not hear yet how it goes
    /// without a question. The same as in Work.
    pub(super) fn has_better_way(&self, facts: &Facts) -> bool {
        use crate::work_sessions::native::scratch_in_tmp;
        if self.mode() != Mode::Smart || facts.command.is_empty() || !scratch_in_tmp(&facts.step, &facts.command, &self.workspace_path) {
            return false;
        }
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.better_told.len() < 10 && state.better_told.insert(facts.command.clone())
    }

    /// What happens with this question in the mode that counts now. A step that would have asked
    /// without "Allow everything" is kept for the list of what ran without a question.
    pub(super) fn by_mode(&self, prompt: &mut ApprovalPrompt) -> Verdict {
        if self.second_look(prompt) {
            return Verdict::Run;
        }
        let verdict = decide(self.mode(), &prompt.facts.step);
        match verdict {
            // A backup model that may only read never acts by itself.
            Verdict::Run if self.lane_read_only.load(Ordering::Relaxed) => Verdict::Ask(ASKS_EACH),
            Verdict::Run if self.everything().is_some() && decide(self.chosen().mode(), &prompt.facts.step) != Verdict::Run => {
                self.note_automatic(prompt);
                Verdict::Run
            }
            Verdict::Run => {
                self.db.append_audit(&self.actor, "chat_mode_allow", &prompt.tool);
                Verdict::Run
            }
            Verdict::Ask(_) if self.free_there(&prompt.facts) => {
                self.note_automatic(prompt);
                Verdict::Run
            }
            Verdict::Ask(why) => {
                if let Some(both) = tools::why(&prompt.tool, &prompt.facts.step) {
                    prompt.facts.why = both;
                } else if !matches!(why, ASKS_EACH | reason::EVERY_TIME) {
                    prompt.facts.why = eva_approvals::why(self.mode(), &prompt.facts.step).unwrap_or_else(|| why.into());
                } else if prompt.facts.why == ASKS {
                    prompt.facts.why = asks_in(self.mode()).into();
                }
                verdict
            }
            Verdict::Refuse(why) => {
                self.db.append_audit(&self.actor, "step_refused", &format!("tool={} {why}", prompt.tool));
                verdict
            }
        }
    }

    /// The person's words in this chat, with those that came with a no in this turn.
    pub(super) fn they_said(&self) -> Vec<String> {
        let mut said = self.db.said_in_chat(&self.dot_id, &self.thread_id);
        said.extend(self.state.lock().map(|st| st.said_with_no.clone()).unwrap_or_default());
        said
    }

    /// In Smart the judge looks at a command that the rules cannot tell. Whether it runs because of
    /// that; a step that the judge stops asks like any other.
    fn second_look(&self, prompt: &mut ApprovalPrompt) -> bool {
        if self.lane_read_only.load(Ordering::Relaxed) || !self.follows() || prompt.facts.judged.is_none() {
            return false;
        }
        let (thread, mode) = (&self.thread_id, self.mode());
        let conversation = format!("{}/{thread}", self.dot_id);
        let talk = || second_look::Talk { said: self.they_said(), began: self.db.chat_began(&self.dot_id, thread) };
        let working = second_look::working_in(&conversation);
        let looked = second_look::look(&self.cfg, &self.db, mode, prompt.facts.step.clone(), prompt.facts.judged.as_deref(), &conversation, &self.workspace_path, &working, talk);
        // The person may have chosen another mode or pressed Stop meanwhile.
        if self.mode() != mode || self.lane_read_only.load(Ordering::Relaxed) || self.cancel.load(Ordering::Relaxed) {
            return false;
        }
        prompt.facts.step = looked.step;
        let runs = !looked.why.is_empty() && decide(mode, &prompt.facts.step) == Verdict::Run;
        if runs {
            self.db.append_audit(&self.actor, "judge_allow", &format!("{} {}", prompt.tool, looked.why));
            self.note_automatic(prompt);
        }
        runs
    }

    /// The mode would ask, and the owner said that work on that computer needs no question. It
    /// counts where "Allow everything" would.
    fn free_there(&self, facts: &Facts) -> bool {
        let runs = |boxes| decide(Mode::Everything(boxes), &facts.step) == Verdict::Run;
        self.follows() && !self.lane_read_only.load(Ordering::Relaxed) && facts.free.is_some_and(runs)
    }

    /// Keep what was allowed without a question, and show it as a step.
    pub(super) fn note_automatic(&self, prompt: &ApprovalPrompt) {
        let what = if prompt.facts.command.is_empty() { &prompt.action_label } else { &prompt.facts.command };
        self.db.note_auto_allowed(&self.scope(), &self.actor, &prompt.tool, what);
        let _ = self.ui_tx.send(UiMsg::Progress("tools".into(), prompt.summary.clone(), None));
    }

    /// The step carries a mark when a person allowed it, and none when the mode did.
    pub(super) fn keep_mark(&self, card: &str, tool: String) {
        let note = self.db.get_approval(card).ok().flatten().and_then(|card| card.decision_note);
        if note.as_deref() != Some(crate::approvals_exec::AUTO_NOTE) {
            if let Ok(mut state) = self.state.lock() {
                state.allowed_by_hand.push_back(tool);
            }
        }
    }

    /// The mode was changed while the card of this question was being made.
    pub(super) fn answer_if_off(&self, prompt: &ApprovalPrompt) {
        if self.follows() && decide(self.mode(), &prompt.facts.step) == Verdict::Run {
            crate::approvals_exec::answer_waiting(&self.db, &self.scope(), self.mode());
        }
    }

    /// Hide what a card must not keep, write out what a screen would hide, and settle whether a mode or a saved permission may answer
    /// it. `screen` is what the card shows of the agent's screen.
    pub(super) fn settle(&self, prompt: &mut ApprovalPrompt, takes_changes: bool, screen: &Value) {
        if crate::approvals_exec::only_a_person(screen) {
            prompt.facts = Facts::new(Step::new(Kind::Acts).with(Some(reason::PERSON_HERE)), reason::PERSON_HERE);
            prompt.session_allow = None;
        }
        if takes_changes {
            prompt.facts.step = std::mem::take(&mut prompt.facts.step).with(Some(reason::EVERY_TIME));
        }
        let vault = &self.db.secrets_vault;
        let ApprovalPrompt { title, action_label, summary, body, detail, facts, .. } = prompt;
        let real = [&*body, &*detail, &facts.command, &facts.change, &facts.address]
            .iter()
            .any(|text| secret_values::in_text(&self.db, text));
        if real {
            facts.step = std::mem::take(&mut facts.step).with(Some(reason::SECRET_VALUE));
        }
        let shown = |text: &str| eva_approvals::visible(&vault.scrub_output(text));
        let Facts { command, change, address, folder, .. } = facts;
        let whole = if command.is_empty() { eva_approvals::visible } else { eva_approvals::visible_command };
        for text in [action_label, summary, body, detail, command] {
            *text = whole(&vault.scrub_output(text));
        }
        *folder = eva_approvals::visible_name(&vault.scrub_output(folder));
        for text in [title, change, address] {
            *text = shown(text);
        }
        prompt.facts.whole_change = prompt.facts.whole_change.take().and_then(|change| change.scrubbed(|text| vault.scrub_output(text)));
        if let Some(change) = &mut prompt.facts.whole_change {
            change.write_out();
        }
        if let Some(app) = &mut prompt.facts.app {
            app.scrub(|text| vault.scrub_output(text));
            app.write_out();
        }
        if let Some((_, label)) = &mut prompt.session_allow {
            *label = shown(label);
        }
        if eva_approvals::asked_each_time(&prompt.facts.step.findings).is_some() {
            prompt.session_allow = None;
            if let Some(app) = &mut prompt.facts.app {
                app.always.clear();
            }
        }
        prompt.facts.covered = self.follows() && decide(Mode::Everything(Boxes::default()), &prompt.facts.step) == Verdict::Run;
    }

    /// What `approvals_exec::answer_waiting` needs to judge a waiting card in another mode.
    pub(super) fn add_step(&self, payload: &mut Value, facts: &Facts) {
        if self.follows() && !self.lane_read_only.load(Ordering::Relaxed) {
            payload["step"] = facts.step.saved();
            payload["has_mode"] = json!(self.access != Access::Each && !self.db.agent.as_ref().is_some_and(|p| p.archived || p.options.ask_changes));
        }
    }
}

/// The fields a client needs to draw the card.
pub(super) fn add_to(payload: &mut Value, facts: &Facts) {
    payload["covered"] = json!(facts.covered);
    let fields = [("why", &facts.why), ("command", &facts.command), ("folder", &facts.folder), ("change", &facts.change), ("address", &facts.address), ("yes", &facts.yes)];
    for (name, text) in fields.into_iter().filter(|(_, text)| !text.is_empty()) {
        payload[name] = json!(text);
    }
    if let Some(change) = &facts.whole_change {
        payload["whole_change"] = json!(change);
    }
    if let Some(app) = &facts.app {
        payload["app"] = json!(app);
    }
}

/// One of the tools that look things up on the web, for "Ask for everything".
pub(super) fn web_prompt(req: &ApprovalRequest, step: Step) -> ApprovalPrompt {
    let page = req.arguments.get("url").and_then(Value::as_str);
    let title = if page.is_some() { "Read a web page" } else { "Search the web" };
    let what = page.or(req.arguments.get("query").and_then(Value::as_str)).unwrap_or(&req.summary).to_string();
    ApprovalPrompt {
        tool: req.tool_name.clone(),
        event_tool_name: req.tool_name.clone(),
        title: title.into(),
        action_label: super::one_line(&what),
        summary: super::one_line(&req.summary),
        body: what.clone(),
        detail: what,
        fingerprint: format!("{}:{}", req.tool_name, super::canonical_json(&req.arguments)),
        step_key: super::approval_step_key(&req.tool_name, &req.arguments),
        session_allow: None,
        facts: Facts { address: page.unwrap_or("").into(), scoped_call: Some(req.arguments.clone()), ..Facts::new(step, ASKS) },
    }
}

/// A web tool that asks first while the chat is in "Ask for everything".
pub(super) struct AskedWeb {
    pub tool: Box<dyn eva_harness::Tool>,
    pub approvals: ApprovalContext,
    pub clock: Arc<super::clock::Clock>,
}

impl eva_harness::Tool for AskedWeb {
    fn name(&self) -> &str {
        self.tool.name()
    }
    fn description(&self) -> &str {
        self.tool.description()
    }
    fn parameters_schema(&self) -> Value {
        self.tool.parameters_schema()
    }
    fn kind(&self) -> eva_harness::ToolKind {
        self.tool.kind()
    }
    fn summarize(&self, arguments: &Value) -> String {
        self.tool.summarize(arguments)
    }
    fn run(&self, arguments: Value, ctx: &eva_harness::ToolContext<'_>) -> eva_harness::ToolOutput {
        if self.approvals.asks_pages() {
            let summary = self.summarize(&arguments);
            let request = ApprovalRequest { tool_name: self.name().into(), kind: self.kind(), summary, arguments: arguments.clone() };
            let step = modes::judge(&self.approvals.db, self.name(), &arguments, &self.approvals.workspace_path);
            self.clock.pause();
            let answer = self.approvals.ask(web_prompt(&request, step));
            self.clock.go_on();
            if answer != ApprovalOutcome::Allow {
                let (why, summary) = not_run(&answer, "this look-up");
                return eva_harness::ToolOutput { content: why, summary, is_error: true, pictures: Vec::new(), change: None };
            }
        }
        self.tool.run(arguments, ctx)
    }
}

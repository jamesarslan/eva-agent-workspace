//! `work_on_computer`: sessions of agents on another computer, and single commands there.
use super::{shown, text, Desk, Origin, To, STOPPED, WORK};
use crate::other_evas::*;
use eva_approvals::{reason, Kind, Step};
use eva_harness::{ApprovalOutcome, ApprovalRequest, Tool, ToolContext, ToolKind, ToolOutput, DEFAULT_MAX_DECLINES};
use eva_machines::other_eva::work::{Done, No as NotDone, Options, Place, Ran, Started, Waiting, Work, MAX_SECONDS};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct WorkOnComputer {
    pub desk: Arc<Desk>,
    /// For the turn: whether it offers this tool. The question is always asked here.
    pub kind: ToolKind,
    pub only_reads: Arc<AtomicBool>,
}

const BACKUP: &str = "A backup model answers now, and it may only look at other computers. Tell the person to ask again when the usual model answers.";
const NO_ANSWER: &str = "Nobody said yes or no, so nothing was done there.";
/// As the turn does it with every other step.
const ENOUGH: &str = "The person said no to several steps in this turn and is not asked again. Go on without this one, or say what you need.";

/// Seconds for a command that names no time.
const SECONDS: u64 = 30;
/// How often one command is sent at most, when what that computer says about it changes.
const ROUNDS: usize = 4;
/// Names in one answer.
const NAMES: usize = 40;

impl Tool for WorkOnComputer {
    fn name(&self) -> &str {
        WORK
    }

    fn description(&self) -> &str {
        "Let an agent work on one of the owner's other computers. do=start: a new agent session there; put the whole task into message, because that agent does not see this chat. do=say: one more message to a session. do=continue: go on with an earlier session, by its id. do=answer: answer a question that the agent asks; a step that needs approval is only for the person. do=interrupt: end what the agent does now and keep the session. do=stop: end an open session, only when the person wants that; \"stop it\" means the one that this chat started, so leave session out. An earlier session from a list has ended already. do=run: one shell command on that computer, in command. After start, say and continue, read the answer with look_on_computer what=read."
    }

    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {
            "computer": {"type": "string", "description": "The name or nickname of the computer, or here for this one."},
            "do": {"type": "string", "enum": ["start", "say", "continue", "answer", "interrupt", "stop", "run"]},
            "message": {"type": "string", "description": "The task, the message or the answer."},
            "command": {"type": "string", "description": "For run, use Windows PowerShell on Windows, sh on Linux and macOS."},
            "project": {"type": "string", "description": "For start and run: the project there, by its name, or for start a folder under the home folder there."},
            "session": {"type": "string", "description": "The id of the session. Leave it out for the one that this chat started."},
            "program": {"type": "string", "description": "For start, only when the person names one, such as Claude Code or OMP."},
            "model": {"type": "string", "description": "For start, only when the person names one."},
            "request": {"type": "string", "description": "For answer: the id of the question, when there are several."},
            "seconds": {"type": "integer", "minimum": 1, "maximum": MAX_SECONDS, "description": "For run: how long it may take."}},
            "required": ["computer", "do"], "additionalProperties": false})
    }

    fn kind(&self) -> ToolKind {
        self.kind
    }

    fn summarize(&self, args: &Value) -> String {
        let place = text(args, "computer").filter(|name| *name != super::OWN).unwrap_or(HERE);
        match args["do"].as_str() {
            Some("start") => format!("Start an agent on {place}"),
            Some("run") => format!("Run a command on {place}"),
            Some("answer") => format!("Answer an agent on {place}"),
            Some("interrupt") => format!("Interrupt an agent on {place}"),
            Some("stop") => format!("Stop a session on {place}"),
            _ => format!("Write to an agent on {place}"),
        }
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let done = self.desk.to(&args).and_then(|to| {
            complete(&to, &args)?;
            if let Some(why) = self.not_done().get(&args.to_string()) {
                return Err(why.clone());
            }
            self.known_there(&to, &args, ctx.cancel)?;
            if self.only_reads.load(Ordering::Relaxed) {
                return Err(BACKUP.into());
            }
            let step = crate::modes::judge(&self.desk.place.db, WORK, &args, ctx.workspace.root());
            let plan = self.desk.wait(ctx.cancel, self.plan(&to, &args))?;
            let act = |freely: Freely| match &plan {
                Plan::Run { project, shown } => self.command(&to, &args, (project, shown), &step, freely, ctx.cancel),
                Plan::Session { start, shown } => {
                    self.ask_the_person(&args, shown, step.clone())?;
                    let there = Self { desk: Arc::new(self.desk.freely(freely)), kind: self.kind, only_reads: Arc::clone(&self.only_reads) };
                    there.desk.wait(ctx.cancel, there.session_work(&to, shown, start.as_ref()))
                }
            };
            match act(self.freely(&to, &args, &step)) {
                // Nobody was asked, and the owner took their yes back there in the meantime.
                Err(why) if why == words::asks_first(to.name()) => act(Freely::No),
                done => done,
            }
        });
        match done {
            Ok(text) => ToolOutput::ok(text, self.summarize(&args)),
            // The person ended the turn. The request may have arrived.
            Err(why) if why == STOPPED => ToolOutput::err(format!("{STOPPED}{DOUBT}")),
            Err(why) => ToolOutput::err(why),
        }
    }
}

impl WorkOnComputer {
    /// The yes given here counts only where all words came from the owner at this computer. What it
    /// still asks about is another matter.
    fn freely(&self, to: &To, args: &Value, step: &Step) -> Freely {
        let both = matches!(to, To::There(m) if free::for_computer(&self.desk.place.db, &m.target).is_some());
        let nothing_risky = Step::new(Kind::Acts).with(Some(reason::REMOTE));
        match both && self.goes_on(args, &nothing_risky) {
            true => Freely::Yes { asked: !self.goes_on(args, step) },
            false => Freely::No,
        }
    }

    /// Nobody is asked about work that the Eva there does not know yet, or that the owner allowed
    /// there a moment ago.
    fn known_there(&self, to: &To, args: &Value, stop: &AtomicBool) -> Result<(), String> {
        let word = match args["do"].as_str() {
            Some("stop") => return Ok(()),
            Some("run") => eva_machines::other_eva::work::CAN_RUN,
            _ => eva_machines::other_eva::work::CAN,
        };
        let To::There(m) = to else { return Ok(()) };
        let computers = &self.desk.computers;
        self.desk.wait(stop, async {
            if free::only_here(&self.desk.place.db, &m.target) {
                computers.ask(m, false).await;
            }
            computers.ready(m, true, word).await.map_err(|refused| refused.text)
        })
    }

    /// What the names in the call stand for on that computer. It is settled before the question, so
    /// that the person says yes to the very things that are sent.
    async fn plan(&self, to: &To, args: &Value) -> Result<Plan, String> {
        let mut shown = args.clone();
        // An agent may invent this one, and nothing goes by it.
        shown.as_object_mut().expect("a call has names").remove("folder");
        if args["do"] == "start" {
            let options = self.options(to).await?;
            let program = program(&options, to, text(args, "program"))?.clone();
            let preset = preset(&options, &program.id, text(args, "model"))?;
            let place = place(&options, to, text(args, "project"))?;
            if let Some(why) = only_in_the_sandbox(&options, to, &program, &place) {
                return Err(why);
            }
            shown["program"] = json!(program.name);
            shown["model"] = json!(preset);
            shown["project"] = json!(place.project.as_ref().map(|_| &place.name));
            shown["folder"] = json!(place.folder.as_ref().map(|folder| format!("~/{folder}")));
            shown.as_object_mut().expect("a call has names").retain(|_, value| !value.is_null());
            return Ok(Plan::Session { start: Some(Start { program, preset, place }), shown });
        }
        if args["do"] != "run" {
            // The one that is left out stands for the session of this chat.
            let id = self.desk.session(to, args)?;
            shown["session"] = json!(id);
            if args["do"] == "answer" {
                let news = self.desk.news(to, &id, u64::MAX, 0).await?;
                let question = question(&news.waiting, to, text(args, "request"))?;
                shown["request"] = json!(question.request);
                shown["question"] = json!(question.text);
            }
            return Ok(Plan::Session { start: None, shown });
        }
        // Name the actual shell on the approval card, never a model's guess.
        shown.as_object_mut().expect("a call has names").remove("shell");
        if windows(to) {
            shown["shell"] = json!("Windows PowerShell");
        }
        let Some(name) = text(args, "project") else { return Ok(Plan::Run { project: None, shown }) };
        let found = place(&self.options(to).await?, to, Some(name))?;
        if found.project.is_none() {
            return Err(format!("There is no project \"{name}\" on {}. Leave project out to run it in the home folder.", to.name()));
        }
        if found.sandbox {
            return Err(shown::refused(to, None));
        }
        shown["project"] = json!(found.name);
        Ok(Plan::Run { project: found.project, shown })
    }

    /// `args` is the call as the person was shown it, with nothing left to look up.
    async fn session_work(&self, to: &To, args: &Value, start: Option<&Start>) -> Result<String, String> {
        let message = text(args, "message").unwrap_or_default().to_string();
        if let Some(start) = start {
            return self.start(to, start, message).await;
        }
        match args["do"].as_str() {
            Some("say" | "continue") => self.go_on(to, self.desk.session(to, args)?, message).await,
            Some("answer") => self.reply(to, args, message).await,
            Some("interrupt") => {
                let id = self.desk.session(to, args)?;
                self.desk.work(to, &Work::SessionInterrupt { id: id.clone() }).await.map_err(|refused| refused.text)?;
                late::interrupted(&self.desk.place.db, &self.desk.place.origin, to.target(), &id);
                Ok(format!("The agent on {} was interrupted. The session is still open.", to.name()))
            }
            _ => self.stop(to, self.desk.session(to, args)?).await,
        }
    }

    /// The result of this session is wanted here.
    fn sent(&self, to: &To, session: &str, place: &str, after: u64) {
        late::sent(&self.desk.place.db, &self.desk.place.origin, to.target(), session, place, after);
        self.desk.computers.look_again_soon(to.target());
    }

    async fn options(&self, to: &To) -> Result<Options, String> {
        match self.desk.work(to, &Work::WorkOptions { below: None }).await {
            Ok(Done::Options(options)) => Ok(options),
            Ok(_) => unreachable!("an answer fits its request"),
            Err(refused) => Err(refused.text),
        }
    }

    async fn start(&self, to: &To, start: &Start, prompt: String) -> Result<String, String> {
        let Start { program, preset, place } = start;
        let ask = |ticket| Work::SessionStart {
            model: None,
            ticket,
            harness: program.id.clone(),
            preset: preset.clone(),
            project: place.project.clone(),
            folder: place.folder.clone(),
            prompt: prompt.clone(),
        };
        let started = started(self.desk.once(to, ask).await.map_err(|refused| refused.text)?);
        self.sent(to, &started.session, &place.name, started.number);
        Ok(format!(
            "{} works on it now on {} in {}, session {}. {}",
            program.name, to.name(), place.name, started.session, self.read_next()
        ))
    }

    /// To an open session of Eva it is a message. An earlier one of any program is opened again.
    async fn go_on(&self, to: &To, id: String, text: String) -> Result<String, String> {
        if id.starts_with(shown::OWN_SESSION) {
            let ask = |ticket| Work::SessionSay { ticket, id: id.clone(), text: text.clone() };
            if let Done::Said(said) = self.desk.once(to, ask).await.map_err(|refused| refused.text)? {
                self.sent(to, &id, "", said.number);
            }
            return Ok(format!("The agent in session {id} on {} has your message. {}", to.name(), self.read_next()));
        }
        let ask = |ticket| Work::SessionContinue { ticket, id: id.clone(), prompt: text.clone() };
        let started = started(self.desk.once(to, ask).await.map_err(|refused| refused.text)?);
        self.sent(to, &started.session, "", started.number);
        Ok(format!("The earlier session goes on on {} as session {}. {}", to.name(), started.session, self.read_next()))
    }

    fn read_next(&self) -> &'static str {
        match self.desk.place.origin {
            Origin::Chat { .. } => {
                "Read it once now with look_on_computer what=read. If the agent is not done by then, tell the person that the result comes into this chat by itself."
            }
            Origin::Work { .. } => "Read its answer with look_on_computer what=read when you need it.",
        }
    }

    /// Only questions. What waits is read again first, so that nothing is taken for a question that
    /// needs the person's yes.
    async fn reply(&self, to: &To, args: &Value, answer: String) -> Result<String, String> {
        let id = self.desk.session(to, args)?;
        let news = self.desk.news(to, &id, u64::MAX, 0).await?;
        let question = question(&news.waiting, to, text(args, "request"))?;
        let ask = Work::SessionAnswer { id: id.clone(), request: question.request.clone(), answer };
        self.desk.work(to, &ask).await.map_err(|refused| refused.text)?;
        self.sent(to, &id, "", news.number);
        Ok(format!("The agent in session {id} on {} has the answer. {}", to.name(), self.read_next()))
    }

    async fn stop(&self, to: &To, id: String) -> Result<String, String> {
        let (computers, place) = (&self.desk.computers, &self.desk.place);
        let stopped = match to {
            To::Here => computers.stop_here(&id, &place.actor).await,
            To::There(_) if !id_ok(&id) => return Err(work_words::refusal(NotDone::Gone, to.name())),
            To::There(m) => {
                let ask = json!({"do": Action::SessionStop, "id": id});
                let written = format!("do=session_stop id={id}");
                computers.change(m, ask, &place.actor, "other_eva_action", written).await.map(|_| ())
            }
        };
        stopped.map_err(|refused| refused.text)?;
        late::ended(&place.db, &place.origin, to.target(), &id);
        computers.look_again_soon(to.target());
        Ok(format!("The session on {} is stopped.", to.name()))
    }

    /// Two computers can want a yes for one command: this one because of the mode here, and the other
    /// one by its own rules. So she is heard first, and the person gets one question with the reasons
    /// of both. Their yes is a stamp from there. It fits this command, in this folder, with these
    /// reasons, once, and nobody but this call knows it.
    ///
    /// What the other computer asks about always comes to the person, whatever this chat may do
    /// without a question: that computer did not run it on its own, so nobody allowed it there.
    fn command(
        &self,
        to: &To,
        args: &Value,
        (project, shown): (&Option<String>, &Value),
        own: &Step,
        freely: Freely,
        stop: &AtomicBool,
    ) -> Result<String, String> {
        let command = text(args, "command").unwrap_or_default();
        let seconds = args["seconds"].as_u64().unwrap_or(SECONDS).clamp(1, MAX_SECONDS.into()) as u32;
        let desk = self.desk.freely(freely);
        // A real key does not leave this computer before the yes, and where nobody is asked here
        // there is nothing to put together.
        let heard_first = !own.findings.iter().any(|f| f.reason == reason::SECRET_VALUE) && !self.goes_on(args, own);
        let hear = || match heard_first {
            true => desk.wait(stop, desk.work(to, &Work::RunAsk { command: command.into(), project: project.clone() })),
            false => Ok(Done::Ran(Ran::Free {})),
        };
        let send = |stamp: Option<String>| {
            let ask = |ticket| Work::Run {
                ticket,
                command: command.into(),
                project: project.clone(),
                seconds,
                yes: stamp.is_some(),
                stamp: stamp.clone(),
            };
            desk.wait(stop, desk.once(to, ask))
        };
        // The reasons from there that the person said yes to.
        let mut allowed: Option<String> = None;
        let mut says = hear();
        let mut left = ROUNDS;
        loop {
            let stamp = match says.map_err(|refused| refused.text)? {
                Done::Ran(Ran::Free {}) => {
                    if allowed.is_none() {
                        if !self.only_looks(to, args, command, own) {
                            self.ask_the_person(args, shown, own.clone())?;
                        }
                        allowed = Some(String::new());
                    }
                    None
                }
                Done::Ran(Ran::Asks { command: about, reason, stamp }) => {
                    if about != command {
                        return Err(Problem::Unreadable.text(to.name()));
                    }
                    if allowed.as_ref() != Some(&reason) {
                        self.ask_the_person(args, shown, both(&reason, own))?;
                        allowed = Some(reason);
                    }
                    Some(stamp)
                }
                Done::Ran(Ran::Ran { code, output, cut }) => return shown::ran(to, code, &output, cut),
                Done::Ran(Ran::Refused { reason }) => return Err(shown::refused(to, step(&reason).refused())),
                _ => unreachable!("an answer fits its request"),
            };
            if left == 0 {
                return Err(work_words::refusal(NotDone::Changed, to.name()));
            }
            left -= 1;
            says = match send(stamp) {
                // The question there is too old, or something about it is different now.
                Err(refused) if refused.code == json!(NotDone::Changed) => hear(),
                says => says,
            };
        }
    }

    fn request(&self, args: &Value) -> ApprovalRequest {
        ApprovalRequest { tool_name: WORK.into(), kind: ToolKind::Command, summary: self.summarize(args), arguments: args.clone() }
    }

    /// A command that only looks needs no yes for being on another computer, when the rules of both
    /// know it as that and the mode here lets the same command run on this computer.
    fn only_looks(&self, to: &To, args: &Value, command: &str, own: &Step) -> bool {
        let call = answer::work::shell(command, windows(to));
        let here = eva_approvals::judge_call("run_command", &call, std::path::Path::new("/"));
        let plain = here.kind == Kind::Check && here.findings.is_empty() && own.findings.iter().all(|f| f.reason == reason::REMOTE);
        plain && self.goes_on(args, &here)
    }

    fn goes_on(&self, args: &Value, step: &Step) -> bool {
        (self.desk.place.goes_on)(&self.request(args), step)
    }

    fn not_done(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.desk.not_done.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `args` is the call of the agent, and `shown` is what stands on the card.
    fn ask_the_person(&self, args: &Value, shown: &Value, step: Step) -> Result<(), String> {
        let noes = self.not_done().values().filter(|why| !why.starts_with(NO_ANSWER)).count();
        if noes >= DEFAULT_MAX_DECLINES && !self.goes_on(args, &step) {
            return Err(ENOUGH.into());
        }
        let why = match (self.desk.place.ask)(&self.request(shown), step) {
            ApprovalOutcome::Allow => return Ok(()),
            ApprovalOutcome::RefusedByRule(why) => {
                return Err(why.unwrap_or_else(|| "A rule of this computer does not allow it. Do not try it in another way.".into()));
            }
            ApprovalOutcome::Declined(why) => why.unwrap_or_else(|| "The person said no. Do not try it in another way.".into()),
            // Nobody said no, and the agent must not hear that somebody did. The question stays open,
            // so its answer can still come in this turn.
            ApprovalOutcome::NoAnswer(Some(why)) => return Err(format!("{NO_ANSWER} ({why})")),
            ApprovalOutcome::NoAnswer(None) => NO_ANSWER.into(),
        };
        self.not_done().insert(args.to_string(), why.clone());
        Err(why)
    }
}

/// What a call does, with nothing left to choose.
enum Plan {
    Run { project: Option<String>, shown: Value },
    /// `start` is there when it starts a session.
    Session { start: Option<Start>, shown: Value },
}

struct Start {
    program: Named,
    preset: Option<String>,
    place: Where,
}

/// Whether a call says all it needs, so that nobody is asked about one that cannot work.
fn complete(to: &To, args: &Value) -> Result<(), String> {
    let has = |name| text(args, name).is_some();
    match args["do"].as_str() {
        Some("run") if matches!(to, To::Here) => Err("For a command on this computer use run_command.".into()),
        Some("run") if !has("command") => Err("Put the command into command.".into()),
        Some("start" | "say" | "continue" | "answer") if !has("message") => Err("Put the text for the agent into message.".into()),
        _ => Ok(()),
    }
}

/// The question for a command that the other computer asks about: her reasons first, because she knows
/// the place where it runs.
fn both(reason: &str, own: &Step) -> Step {
    let there = step(reason).with(Some(reason::EVERY_TIME));
    own.findings.iter().fold(there, |step, finding| step.with(Some(finding.reason)))
}

/// The reasons of the other Eva, with the words of this one. An unknown one always asks.
fn step(reason: &str) -> Step {
    Step::restored(&json!({"kind": "acts", "reasons": reason.split_whitespace().collect::<Vec<_>>()}))
}

fn started(done: Done) -> Started {
    match done {
        Done::Started(started) => started,
        _ => unreachable!("an answer fits its request"),
    }
}

/// "claude code", "Claude-Code" and "claude" are the same name.
fn squashed(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.take(NAMES).collect::<Vec<_>>().join(", ")
}

fn windows(to: &To) -> bool {
    match to {
        To::Here => cfg!(windows),
        To::There(machine) => machine.os == Some(eva_machines::RemoteOs::Windows),
    }
}

/// The one that is there. Of several nobody can tell which one was meant.
fn only<T>(mut found: impl Iterator<Item = T>) -> Option<T> {
    found.next().filter(|_| found.next().is_none())
}

pub(super) type Named = eva_machines::other_eva::work::Named;

/// The program that was named, or the one that the owner uses there.
pub(super) fn program<'a>(options: &'a Options, to: &To, name: Option<&str>) -> Result<&'a Named, String> {
    let there = &options.programs;
    let Some(name) = name else {
        return there.first().ok_or_else(|| format!("Eva can start no agent program on {}.", to.name()));
    };
    let wanted = squashed(name);
    let same = |p: &&Named| squashed(&p.name) == wanted || squashed(&p.id) == wanted;
    let near = |p: &&Named| squashed(&p.name).contains(&wanted);
    there.iter().find(same).or_else(|| only(there.iter().filter(near))).ok_or_else(|| {
        format!("Eva cannot start \"{name}\" on {}. She can start: {}.", to.name(), list(there.iter().map(|p| p.name.as_str())))
    })
}

fn preset(options: &Options, program: &str, name: Option<&str>) -> Result<Option<String>, String> {
    let Some(name) = name else { return Ok(None) };
    let wanted = squashed(name);
    let mut there = options.presets.iter().filter(|p| p.program == program).map(|p| p.name.as_str());
    let all: Vec<&str> = there.by_ref().collect();
    let found = all.iter().find(|p| squashed(p) == wanted).or_else(|| only(all.iter().filter(|p| squashed(p).contains(&wanted))));
    match found {
        Some(found) => Ok(Some(found.to_string())),
        None if all.is_empty() => Err("This program chooses its model there. Leave model out.".into()),
        None => Err(format!("There is no model \"{name}\" there. The models are: {}.", list(all.into_iter()))),
    }
}

/// Where the agent works.
#[derive(Debug)]
pub(super) struct Where {
    pub(super) project: Option<String>,
    folder: Option<String>,
    name: String,
    /// It is a project that works only in the sandbox, or it is inside one.
    sandbox: bool,
}

/// The id of the program that has no sandbox.
const NATIVE: &str = "eva";

/// Why this program cannot work in a project that allows only the sandbox. Said before anybody is
/// asked, because a yes would change nothing.
fn only_in_the_sandbox(options: &Options, to: &To, program: &Named, place: &Where) -> Option<String> {
    if !place.sandbox || (program.id != NATIVE && !options.no_sandbox) {
        return None;
    }
    let project = format!("{} on {}", place.name, to.name());
    if options.no_sandbox {
        return Some(format!("No agent can work in {project} now, because this project works only in the sandbox and that computer has none. On Linux the sandbox needs Bubblewrap. Tell the person."));
    }
    let others: Vec<&str> = options.programs.iter().filter(|p| p.id != NATIVE).map(|p| p.name.as_str()).collect();
    let instead = match others.is_empty() {
        true => format!("No other agent program is on {}. Tell the person.", to.name()),
        false => format!("Name another program there: {}.", list(others.into_iter())),
    };
    Some(format!("Eva Native cannot work in {project}, because this project works only in the sandbox there. {instead}"))
}

/// The name of a project, with its folder when another one has the same name.
fn label(options: &Options, project: &Place) -> String {
    let same = options.projects.iter().filter(|p| p.name.eq_ignore_ascii_case(&project.name)).count();
    if same > 1 { format!("{} ({})", project.name, project.mark()) } else { project.name.clone() }
}

pub(super) fn place(options: &Options, to: &To, name: Option<&str>) -> Result<Where, String> {
    let all = &options.projects;
    let known = || match all.len() {
        0 => format!("There is no project on {} yet. Name a folder under the home folder there.", to.name()),
        _ => {
            let names: Vec<String> = all.iter().map(|p| label(options, p)).collect();
            format!("The projects on {} are: {}.", to.name(), list(names.iter().map(String::as_str)))
        }
    };
    let inside = |folder: &str| {
        let below = |p: &&Place| folder.strip_prefix(p.mark()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        all.iter().filter(below).any(|p| p.sandbox)
    };
    let project = |p: &Place| Where { project: Some(p.id.clone()), folder: None, name: label(options, p), sandbox: p.sandbox || inside(&p.folder) };
    let Some(name) = name else {
        return match all.as_slice() {
            [only] => Ok(project(only)),
            _ => Err(format!("Name the project. {} Take the one that fits what the person said, or ask them.", known())),
        };
    };
    let normalized = windows(to).then(|| name.replace('\\', "/"));
    let name = normalized.as_deref().unwrap_or(name).trim_end_matches('/');
    let exact = |p: &&Place| p.id == name || p.mark() == name || label(options, p) == name;
    if let Some(found) = all.iter().find(exact) {
        return Ok(project(found));
    }
    // Only a whole name counts. The last part of a path can be the name of another project.
    let same: Vec<&Place> = all.iter().filter(|p| p.name.eq_ignore_ascii_case(name)).collect();
    match same.as_slice() {
        [found] => return Ok(project(found)),
        [] => {}
        several => match only(several.iter().filter(|p| p.name == name)) {
            Some(found) => return Ok(project(found)),
            None => return Err(format!("Several projects on {} have the name \"{name}\". Name one by its folder: {}.", to.name(), list(several.iter().map(|p| p.mark())))),
        },
    }
    let folder = name.strip_prefix("~/").unwrap_or(name);
    if folder.starts_with(['/', '~']) || folder.is_empty() || folder.contains([':', '\\']) || folder.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err(format!("There is no project \"{name}\". {}", known()));
    }
    // Its own rules count for a folder that is a project already.
    let full = format!("~/{folder}");
    if let Some(found) = all.iter().find(|p| p.folder == full) {
        return Ok(project(found));
    }
    Ok(Where { project: None, sandbox: inside(&full), folder: Some(folder.into()), name: folder.into() })
}

/// The question that is meant. A step that needs a yes is never one.
fn question<'a>(waiting: &'a [Waiting], to: &To, request: Option<&str>) -> Result<&'a Waiting, String> {
    let named = |w: &&Waiting| request.is_none_or(|id| w.request == id);
    let mut questions = waiting.iter().filter(|w| !w.approval).filter(named);
    match (questions.next(), questions.next()) {
        (Some(one), None) => Ok(one),
        (Some(_), Some(_)) => Err(format!("The agent asks several questions. Name one in request: {}.", list(waiting.iter().filter(|w| !w.approval).map(|w| w.request.as_str())))),
        (None, _) if waiting.iter().any(|w| w.approval) => Err(format!(
            "The agent waits for a yes or no to a step, and only the person can give it: on the page of this session, under Computers, {}.",
            to.name()
        )),
        (None, _) => Err("The agent asks nothing now. Write to it with do=say.".into()),
    }
}

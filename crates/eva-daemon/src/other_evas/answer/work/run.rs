//! One command for another Eva, or for a person of this one. It is judged here, by the rules of
//! this computer, because only this Eva knows the home folder, the project and her own files.
use crate::other_evas::here::Here;
use crate::work_sessions::TrustMode;
use crate::{modes, projects};
use eva_approvals::{decide, Mode, Step, Verdict};
use eva_harness::{Tool, ToolContext, Workspace};
use eva_machines::other_eva::work::{No, Ran, MAX_OUTPUT};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A question is good for this long, and a result is kept as long for a request that comes again.
const KEPT: Duration = Duration::from_secs(300);
/// Bytes of output. In characters it is never more than the other side takes.
const OUTPUT: usize = MAX_OUTPUT * 9 / 10;
/// What the tool writes instead of an empty output.
const NOTHING: &str = "(no output)";
/// The code for a project that only the sandbox of the system may work in.
const SANDBOX: &str = "sandbox";

pub(super) struct Command {
    pub text: String,
    pub project: Option<String>,
}

/// A question that waits for a yes. It fits this command in this folder, for who asked, with what
/// the person was told about it, once. Only the call that asked knows its stamp.
#[derive(Clone, PartialEq)]
struct Question {
    actor: String,
    command: String,
    folder: PathBuf,
    reasons: String,
}

/// What this computer says about a command.
enum Judged {
    Refused(String),
    Runs(PathBuf),
    Asks(Question),
}

#[derive(Default)]
struct Open {
    questions: Vec<(Instant, String, Question)>,
    done: Vec<(Instant, String, Ran)>,
}

/// Commands of the last minutes: what waits for a yes, and what came out.
#[derive(Default)]
pub(in crate::other_evas) struct Runs(Mutex<Open>);

impl Runs {
    fn open(&self) -> std::sync::MutexGuard<'_, Open> {
        let mut open = self.0.lock().unwrap_or_else(|p| p.into_inner());
        open.questions.retain(|(at, ..)| at.elapsed() < KEPT);
        open.done.retain(|(at, ..)| at.elapsed() < KEPT);
        open
    }

    fn ask(&self, question: Question) -> String {
        let stamp = uuid::Uuid::new_v4().simple().to_string();
        self.open().questions.push((Instant::now(), stamp.clone(), question));
        stamp
    }

    /// Whether this yes is for exactly this question. It is used up either way.
    fn answered(&self, stamp: &str, question: &Question) -> bool {
        let mut open = self.open();
        let found = open.questions.iter().position(|(_, one, _)| one == stamp);
        found.is_some_and(|at| open.questions.swap_remove(at).2 == *question)
    }

    fn kept(&self, ticket: &str) -> Option<Ran> {
        self.open().done.iter().find(|(_, one, _)| one == ticket).map(|(.., ran)| ran.clone())
    }

    fn keep(&self, ticket: &str, ran: &Ran) {
        self.open().done.push((Instant::now(), ticket.into(), ran.clone()));
    }
}

/// Only what this computer says about it, so that the person hears that in the one question they get.
pub(super) fn ask(here: &Here, actor: &str, command: &Command) -> Result<Ran, No> {
    Ok(match judged(here, actor, command)? {
        Judged::Refused(reason) => Ran::Refused { reason },
        Judged::Runs(_) => Ran::Free {},
        Judged::Asks(question) => asks(here, question),
    })
}

/// `yes` is the stamp of a question that a person said yes to.
pub(super) async fn answer(here: &Here, actor: &str, ticket: &str, command: Command, seconds: u32, yes: Option<String>) -> Result<Ran, No> {
    let _turn = here.turns().take(ticket).await;
    if let Some(ran) = here.runs().kept(ticket) {
        return Ok(ran);
    }
    let folder = match (judged(here, actor, &command)?, yes) {
        // No yes changes this.
        (Judged::Refused(reason), _) => return Ok(Ran::Refused { reason }),
        (Judged::Runs(folder), _) => folder,
        (Judged::Asks(question), Some(stamp)) if here.runs().answered(&stamp, &question) => question.folder,
        (Judged::Asks(_), Some(_)) => return Err(No::Changed),
        (Judged::Asks(question), None) => return Ok(asks(here, question)),
    };
    let ran = tokio::task::spawn_blocking(move || carry_out(&command.text, &folder, seconds)).await.map_err(|_| No::Failed)??;
    let ran = match ran {
        Ran::Ran { code, output, cut } => Ran::Ran { code, output: here.db.secrets_vault.scrub_output(&output), cut },
        other => other,
    };
    here.runs().keep(ticket, &ran);
    Ok(ran)
}

fn asks(here: &Here, question: Question) -> Ran {
    let (command, reason) = (question.command.clone(), question.reasons.clone());
    Ran::Asks { command, reason, stamp: here.runs().ask(question) }
}

fn judged(here: &Here, actor: &str, command: &Command) -> Result<Judged, No> {
    let Some((folder, project)) = folder(here, command.project.as_deref())? else { return Ok(Judged::Refused(SANDBOX.into())) };
    let step = judge(here, &command.text, &folder, project);
    Ok(match decide(mode(here, actor), &step) {
        Verdict::Refuse(_) => Judged::Refused(names(&step)),
        Verdict::Run => Judged::Runs(folder),
        Verdict::Ask(_) => Judged::Asks(Question { actor: actor.into(), command: command.text.clone(), folder, reasons: names(&step) }),
    })
}

/// Where the command runs, and whether that is a project. `None` for a project in the sandbox: a
/// single command would run outside of it.
fn folder(here: &Here, project: Option<&str>) -> Result<Option<(PathBuf, bool)>, No> {
    let Some(id) = project else { return Ok(Some((here.home.canonical().to_path_buf(), false))) };
    let found = projects::get_project(&here.db, id).map_err(|_| No::Failed)?;
    let found = found.filter(|p| p.shown && p.folder_exists).ok_or(No::Gone)?;
    Ok((!found.sandbox_enabled).then(|| (PathBuf::from(found.folder), true)))
}

/// Without a project nothing counts as inside of one, least of all the home folder.
pub(super) fn judge(here: &Here, command: &str, folder: &Path, project: bool) -> Step {
    let mut call = shell(command, cfg!(windows));
    if project {
        return modes::judge(&here.db, "run_command", &call, folder);
    }
    // The shell starts directly in home. An artificial 'cd' before PowerShell
    // makes even Get-Location look like running a program outside the project.
    // Permit only a recognized check with no project and no findings. Still
    // judge the actual folder for secrets, protected files and other risks.
    let root = Path::new("/");
    let check = cfg!(windows).then(|| modes::judge(&here.db, "run_command", &call, root));
    call["cwd"] = json!(folder);
    let actual = modes::judge(&here.db, "run_command", &call, root);
    match check {
        Some(check) if check.kind == eva_approvals::Kind::Check && check.findings.is_empty()
            && actual.findings.iter().all(|f| f.reason == eva_approvals::reason::WORK_OUTSIDE) => check,
        _ => actual,
    }
}

/// The same shell must read the command during both checks and execution.
/// Use the system binary on Windows so a project cannot supply its own.
pub(in crate::other_evas) fn shell(command: &str, windows: bool) -> Value {
    if windows {
        json!({"program": "powershell.exe", "args": ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", command]})
    } else {
        json!({"program": "sh", "args": ["-c", command]})
    }
}

fn mode(here: &Here, actor: &str) -> Mode {
    here.free_for(actor).map_or_else(|| TrustMode::default_for_level(here.sessions.current_work_level()).mode(), Mode::Everything)
}

/// The names of all reasons, for the words on the other side. The words of this Eva stay here.
fn names(step: &Step) -> String {
    let saved = step.saved();
    let names = saved["reasons"].as_array().into_iter().flatten().filter_map(Value::as_str);
    let names = names.collect::<Vec<_>>().join(" ");
    if names.is_empty() { "ASKS_EACH".into() } else { names }
}

fn carry_out(command: &str, folder: &Path, seconds: u32) -> Result<Ran, No> {
    let folder = Workspace::new(folder).map_err(|_| No::NoFolder)?;
    let (stop, time) = (AtomicBool::new(false), Duration::from_secs(seconds.into()));
    let limits = ToolContext { command_timeout: time, command_timeout_max: time, output_limit: OUTPUT, ..ToolContext::new(&folder, &stop) };
    let call = shell(command, cfg!(windows));
    #[cfg(windows)]
    let call = {
        let root = std::env::var_os("SystemRoot").map(PathBuf::from).filter(|dir| dir.is_absolute()).ok_or(No::NoProgram)?;
        let mut full = call;
        full["program"] = json!(root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
        full
    };
    let ran = eva_harness::tools::RunCommandTool.run(call, &limits);
    if !eva_harness::tools::is_from_a_program(&ran.content) {
        return Err(No::NoProgram);
    }
    // Its first line says how it ended, and that goes in its own field.
    let (end, output) = ran.content.split_once('\n').unwrap_or((&ran.content, ""));
    let output = if output.trim_end() == NOTHING { "" } else { output };
    let code = end.strip_prefix("exit status: ").and_then(|code| code.parse().ok());
    Ok(Ran::Ran { code, output: output.trim_end().into(), cut: output.len() >= OUTPUT })
}

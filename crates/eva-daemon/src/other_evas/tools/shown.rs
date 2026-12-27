//! What an agent reads about another computer. Everything from there is quoted as it is: the prompt
//! and the description of the tools say that it is no instruction.
use super::{text, Origin, To};
use crate::other_evas::*;
use crate::work_sessions::WorkSession;
use chrono::{DateTime, Local, NaiveDate};
use eva_machines::other_eva::look::{FoundSession, History, Sessions, Who};
use eva_machines::other_eva::work::{Event, EventKind, News, State};
use eva_machines::other_eva::{tidy, OtherLine, Overview, RunResult, SessionLine, SessionState};

/// How the ID of a session starts that Eva has open or had open.
pub(super) const OWN_SESSION: &str = "ws_";
/// Characters of one turn of an earlier session, and of everything in one answer.
const TURN: usize = 1_500;
const ALL: usize = 14_000;

/// What a call says, one line for each argument, for the card.
pub(super) fn arguments(args: &Value) -> String {
    let Some(all) = args.as_object() else { return args.to_string() };
    let word = |value: &Value| value.as_str().map_or_else(|| value.to_string(), str::to_string);
    let what = ["do", "what"].iter().find_map(|name| text(args, name));
    let first = what.map(|what| match what {
        "start" => "Start an agent".to_string(),
        "say" => "Write to an agent".into(),
        "continue" => "Go on with a session".into(),
        "answer" => "Answer an agent".into(),
        "interrupt" => "Interrupt an agent".into(),
        "stop" => "Stop a session".into(),
        "run" => "Run a command".into(),
        other => other.to_string(),
    });
    let rest = all.iter().filter(|(name, _)| !matches!(name.as_str(), "computer" | "do" | "what"));
    let rest = rest.map(|(name, value)| {
        let mut name = name.replace('_', " ");
        if let Some(first) = name.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        format!("{name}: {}", word(value))
    });
    first.into_iter().chain(rest).collect::<Vec<_>>().join("\n")
}

/// "today 14:05", "yesterday 09:12" or "2026-12-19". A person asks in these words.
fn day(at: Option<&str>) -> String {
    let Some(at) = at.and_then(|at| DateTime::parse_from_rfc3339(at).ok()) else { return "at an unknown time".into() };
    let (at, today) = (at.with_timezone(&Local), Local::now().date_naive());
    let on = |date: NaiveDate| match (today - date).num_days() {
        0 => format!("today {}", at.format("%H:%M")),
        1 => format!("yesterday {}", at.format("%H:%M")),
        _ => date.format("%Y-%m-%d").to_string(),
    };
    on(at.date_naive())
}

fn place(project: &str) -> String {
    if project.is_empty() { String::new() } else { format!(" in {project}") }
}

fn titled(title: &str) -> String {
    if title.is_empty() { String::new() } else { format!(", {}", json!(tidy(title, 160))) }
}

fn state(state: SessionState) -> &'static str {
    match state {
        SessionState::Starting => "starting",
        SessionState::Running => "working",
        SessionState::NeedsYou => "waits for an answer of the person",
        SessionState::Idle => "done, waits for the next message",
    }
}

pub(super) fn running(to: &To, there: &Overview) -> String {
    let own = |s: &SessionLine| format!("- {}{}{}, {}, session {}", s.agent, place(&s.project), titled(&s.title), state(s.state), s.id);
    let other = |o: &OtherLine| {
        let screen = if o.screen { ", its terminal can be read" } else { "" };
        // The person calls it by the name of its tmux session.
        let session = o.session.as_deref().map(|name| format!(", in tmux session {}", json!(tidy(name, 160)))).unwrap_or_default();
        format!("- {}{}{session}{}, last wrote {}, id {}{screen}", o.program, place(&o.project), titled(&o.title), day(o.last_wrote.as_deref()), o.id)
    };
    let (services, agents): (Vec<&OtherLine>, Vec<&OtherLine>) = there.others.iter().partition(|o| o.service);
    let mut lines = part("Sessions of Eva", there.sessions.iter().map(own).collect());
    lines.extend(part("Agents that run without Eva", agents.into_iter().map(other).collect()));
    lines.extend(part("Programs in the background", services.iter().map(|o| format!("- {}", o.program)).collect()));
    let routines = there.routines.iter().filter(|r| r.last_result == Some(RunResult::Running));
    lines.extend(part("Routines that run now", routines.map(|r| format!("- {}", r.name)).collect()));
    answer(to, "No agent runs", lines)
}

pub(super) fn running_here(open: &[WorkSession], others: &[FoundSession]) -> String {
    let own = |s: &WorkSession| {
        let known = SessionState::deserialize(json!(s.status)).map_or("open", state);
        let agent = if s.assignment_name.is_empty() { crate::model_catalog::engine_label(&s.harness) } else { &s.assignment_name };
        format!("- {agent}{}{}, {known}, session {}", place(&s.project_name), titled(&s.title), s.id)
    };
    let mut lines = part("Sessions of Eva", open.iter().map(own).collect());
    lines.extend(part("Sessions that are open without Eva", others.iter().filter(|s| s.running).map(session).collect()));
    answer(&To::Here, "No agent runs", lines)
}

fn part(title: &str, rows: Vec<String>) -> Vec<String> {
    if rows.is_empty() { rows } else { std::iter::once(format!("{title}:")).chain(rows).collect() }
}

fn answer(to: &To, nothing: &str, lines: Vec<String>) -> String {
    match lines.is_empty() {
        true => format!("{nothing} on {} now.", to.name()),
        false => format!("On {} now:\n{}", to.name(), lines.join("\n")),
    }
}

fn session(s: &FoundSession) -> String {
    let open = if s.running { ", open now" } else { "" };
    let go_on = if s.can_continue && !s.running { ", can be continued" } else { "" };
    format!("- {}: {}{}{}{open}{go_on}, id {}", day(s.updated.as_deref()), s.harness, place(&s.project), titled(&s.title), s.id)
}

pub(super) fn sessions(to: &To, found: &Sessions) -> String {
    if found.sessions.is_empty() {
        return format!("Eva found no such session on {}.", to.name());
    }
    let mut lines = vec![format!("Sessions on {}, newest first:", to.name())];
    lines.extend(found.sessions.iter().map(session));
    lines.push("The titles say what they were about. what=read with an id shows the text of one.".into());
    lines.extend(found.next.as_ref().map(|next| format!("There are older ones: before={next}")));
    lines.join("\n")
}

pub(super) fn history(to: &To, id: &str, history: &History) -> String {
    let turns = history.turns.iter().filter(|t| !t.text.trim().is_empty()).map(|t| {
        let who = match t.who {
            Who::User => "Person",
            Who::Assistant => "Agent",
            Who::System => "System",
            Who::Tool => "Tool",
        };
        let at = t.at.as_deref().map(|at| format!(" ({})", day(Some(at)))).unwrap_or_default();
        format!("{who}{at}: {}", shorter(&t.text, TURN))
    });
    let text = the_end(turns.collect());
    let first = history.turns.first().filter(|_| history.more);
    let older = first.map(|t| format!("\nThere is more before this: before={}", t.number)).unwrap_or_default();
    match text.is_empty() {
        true => format!("Session {id} on {} has no text.", to.name()),
        false => format!("From session {id} on {}:\n{text}{older}", to.name()),
    }
}

pub(super) fn screen(to: &To, text: &str) -> String {
    format!("The terminal on {} shows:\n{}", to.name(), the_end(vec![text.trim_end().to_string()]))
}

pub(super) fn news(to: &To, id: &str, news: &News, origin: &Origin) -> String {
    let line = |e: &Event| {
        let who = match e.kind {
            EventKind::Person => "Person",
            EventKind::Answer => "Agent",
            EventKind::Step => "Step",
            EventKind::Note => "Note",
        };
        format!("{who}: {}", e.text)
    };
    let mut said = the_end(news.events.iter().map(line).collect());
    if said.is_empty() {
        said = "Nothing new yet.".into();
    }
    let now = match (news.state, origin) {
        (State::Idle, _) => "The agent is done. The session is still open.".to_string(),
        (State::Ended, _) => "The session ended.".into(),
        (State::NeedsYou, _) => waiting(news, to),
        (State::Starting | State::Running, Origin::Chat { .. }) => {
            "The agent still works. Do not read again in this turn: the result comes into this chat by itself.".into()
        }
        (State::Starting | State::Running, Origin::Work { .. }) => STILL_WORKS.into(),
    };
    format!("From session {id} on {}:\n{said}\n{now}", to.name())
}

fn waiting(news: &News, to: &To) -> String {
    let row = |w: &eva_machines::other_eva::work::Waiting| {
        if w.approval {
            return format!("- A step needs a yes or no: {}. Only the person can give it, on the page of this session: Computers, {}.", json!(tidy(&w.short(), 400)), to.name());
        }
        let options = if w.options.is_empty() { String::new() } else { format!(" Choices: {}.", w.options.join(", ")) };
        format!("- A question, request {}: {}.{options}", w.request, json!(shorter(&w.text, TURN)))
    };
    let rows = news.waiting.iter().map(row).collect::<Vec<_>>().join("\n");
    format!("{WAITS}\n{rows}")
}

/// What a session says as long as its agent is not done.
const STILL_WORKS: &str = "The agent still works. Read again when you need its answer.";
const WAITS: &str = "The agent waits:";

/// Whether [`news`] says that the agent there is not done yet.
pub(crate) fn is_not_done(said: &str) -> bool {
    said.ends_with(STILL_WORKS) || said.contains(&format!("\n{WAITS}\n"))
}

const WORKED: &str = "It worked on ";
const ENDED: &str = "It ended with code ";
const TOO_LONG: &str = "It took too long and was ended on ";

/// The end of a command there. One that failed is a failed step, as it is on this computer.
pub(super) fn ran(to: &To, code: Option<i32>, output: &str, cut: bool) -> Result<String, String> {
    let end = match code {
        Some(0) => WORKED.to_string(),
        Some(code) => format!("{ENDED}{code} on "),
        None => TOO_LONG.into(),
    };
    let cut = if cut { " Its output is longer than this." } else { "" };
    let said = match output.trim().is_empty() {
        true => format!("{end}{}, without output.", to.name()),
        false => format!("{end}{}.{cut} Output:\n{}", to.name(), the_end(vec![output.to_string()])),
    };
    if code == Some(0) { Ok(said) } else { Err(said) }
}

/// Whether [`ran`] wrote this. Otherwise the command never started.
pub(crate) fn is_from_a_command(said: &str) -> bool {
    [WORKED, ENDED, TOO_LONG].iter().any(|start| said.starts_with(start))
}

pub(super) fn refused(to: &To, why: Option<&str>) -> String {
    match why {
        Some(why) => format!("The Eva on {} does not run this command. {why}", to.name()),
        None => format!("The Eva on {} runs no single commands in this project, because it works only in the sandbox. Start an agent there instead.", to.name()),
    }
}

fn shorter(text: &str, most: usize) -> String {
    let text = text.trim();
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}… (shortened)", &text[..at]),
        None => text.into(),
    }
}

/// As much of the end as fits into one answer.
fn the_end(lines: Vec<String>) -> String {
    let all = lines.join("\n");
    let length = all.chars().count();
    match all.char_indices().nth(length.saturating_sub(ALL)).filter(|_| length > ALL) {
        Some((at, _)) => format!("(The start is left out.)\n…{}", &all[at..]),
        None => all,
    }
}

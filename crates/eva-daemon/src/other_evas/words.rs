//! The words for a copy, once for the web page and the terminal. Everything that came from the
//! other computer is a name, a text of the agent or one of a few known codes.
use crate::agent_spaces::copy::{Bundle, Change, No, Part, Plan, Received, RoutineCopy, Todo, Unfinished, Why};
use eva_machines::other_eva::{look, Basics};
use serde_json::{json, Value};

pub(super) const HERE: &str = "this computer";

/// `place` is the computer that said no.
pub(super) fn refusal(no: No, place: &str) -> String {
    match no {
        No::Gone => format!("That is no longer on {place}. Refresh to see what is there."),
        No::Archived => format!("This agent is archived or switched off on {place}. Restore it there first."),
        No::Secret => "The agent, one of its skills or one of its routines seems to hold a password or key. Remove it from the text first. Nothing was copied.".into(),
        No::TooLarge => "This agent has too much text to copy in one go. Nothing was copied.".into(),
        No::Unreadable => format!("Eva could not use what {place} sent. It may hold hidden control characters, or come from another version of Eva."),
        No::NameTaken => format!("Two different agents on {place} match this one, by name and by id. Rename one of them first."),
        No::Busy => format!("This agent is answering on {place} now. Wait for it to finish, then try again."),
        No::Changed => "Something changed since you looked. Review the copy again.".into(),
        No::AlreadyRunning => format!("This routine is already running on {place}."),
        No::NotAllowed => format!("The Eva on {place} takes copies only on macOS and Linux."),
        No::Failed => format!("Eva could not do that on {place}. Look at that Eva to see why."),
    }
}

/// `place` is the computer that could not answer a question.
pub(super) fn look_refusal(no: look::No, place: &str) -> String {
    match no {
        look::No::Gone => format!("That is no longer on {place}, or cannot be read right now. Look again to see what is there."),
        look::No::TerminalOff => format!("The terminal is switched off on {place} (terminal.enabled in eva.toml), so Eva shows no text of one."),
        look::No::Failed => format!("Eva could not read that on {place}. Look at that Eva to see why."),
    }
}

/// An agent never reads this: the person is asked, and it goes there again.
pub(super) fn asks_first(place: &str) -> String {
    format!("{place} no longer lets this Eva work there without a question. Nothing was done there.")
}

/// The owner took their yes to free work back, and that computer does not know it yet.
pub(super) fn not_told(place: &str) -> String {
    format!("{place} did not answer. Agents that Eva started there go on without asking until she reaches it. {}", end_it_there(place))
}

/// The same for a computer that is removed, so nobody tells it later.
pub(super) fn left_alone(place: &str) -> String {
    format!("{place} did not answer. Agents that Eva started there go on without asking. {}", end_it_there(place))
}

fn end_it_there(place: &str) -> String {
    format!("To end that, turn off \u{201c}Let my other Evas work freely here\u{201d} on {place}.")
}

/// Where no request can come from the `eva` command, such as on Windows.
pub(super) fn only_by_command(place: &str) -> String {
    format!("The Eva on {place} takes this from another computer only on macOS and Linux.")
}

/// Older Windows versions and computers without a local Work channel.
pub(super) fn not_on_windows(place: &str) -> String {
    format!("Windows on {place} has no local Work channel. Update both Eva and its command there, check that local access is on and restart Eva. You can also choose Open its Eva in the menu of {place}.")
}

pub(super) fn not_added(place: &str) -> String {
    format!("Eva has not looked at the Eva on {place} yet. Choose Look for Eva at {place} under Computers first.")
}

/// Its version decides what helps. The same number says nothing: an Eva that was not published
/// yet has the number of the last one that was.
pub(super) fn no_overview(place: &str, there: &Basics) -> String {
    let number = |v: &str| v.split('.').map(|n| n.parse().unwrap_or(0)).collect::<Vec<u32>>();
    let here = env!("CARGO_PKG_VERSION");
    if number(&there.version) < number(here) {
        format!("Eva {} on {place} is older than this one and cannot show its agents and routines here. Update it there.", there.version)
    } else {
        let too = if there.version == here { " too" } else { "" };
        format!("The Eva on {place} is version {}{too}, but was made before it could show its agents and routines here. The next published version can.", there.version)
    }
}

fn why(why: Why, place: &str) -> String {
    match why {
        Why::StarterName => "Eva includes a starter skill with this name.".into(),
        Why::DatePassed => "Its date has passed.".into(),
        Why::NoRoom => format!("There is no room for another routine on {place}."),
        Why::RoutinesOff => format!("Scheduled routines are switched off on {place}."),
    }
}

fn part(part: Part) -> &'static str {
    match part {
        Part::Name => "name",
        Part::Role => "role",
        Part::Instructions => "instructions",
        Part::Look => "look and style",
        Part::Skills => "selected skills",
    }
}

fn todo(todo: Todo, place: &str) -> String {
    match todo {
        Todo::Model => format!("Choose a model for it on {place}. It uses the default model until then."),
        Todo::Accounts => format!("Choose which connected accounts it may use on {place}. It starts with none."),
        Todo::Project => format!("Choose a project for it on {place}."),
        Todo::Screen => format!("Give it a browser or desktop on {place} if it needs one."),
        Todo::OtherSkills => format!("Some skills it uses are not in the skill library and stay behind. Choose skills for it on {place}."),
        Todo::SelectSkills => format!("Select the copied skills for this agent on {place}. It does not use them until then."),
        Todo::RoutineAccounts => format!("Choose the connected accounts for its routines on {place}."),
        Todo::RoutineSites => format!("Choose the sites for its routines on {place}."),
        Todo::TurnOnRoutines => format!("Turn on its routines on {place} when you are ready. They arrive switched off."),
        Todo::ReadOnly => format!("It arrives read-only, because the safety level on {place} is Safe."),
    }
}

fn routine(r: &RoutineCopy) -> Value {
    json!({"prompt": r.prompt, "when": crate::custom_schedule_label(&r.schedule)})
}

/// Everything that a copy sends and changes, for the owner to read before confirming, with every
/// sign that a page would hide.
/// `place` is the computer that receives it.
pub(super) fn review(copy: &Bundle, plan: &Plan, place: &str) -> Value {
    let skills = copy.skills.iter().zip(&plan.skills).map(|(sent, p)| {
        json!({
            "name": p.name, "change": p.change, "why": p.why.map(|w| why(w, place)),
            "used_by": p.used_by, "files": sent.files(),
        })
    });
    let routines = copy.routines.iter().zip(&plan.routines).map(|(sent, p)| {
        json!({
            "name": p.name, "change": p.change, "why": p.why.map(|w| why(w, place)),
            "switches_off": p.switches_off, "new": routine(sent), "now": p.now.as_ref().map(routine),
        })
    });
    eva_approvals::visible_json(&json!({
        "place": place,
        "agent": {
            "name": copy.agent.name, "change": plan.agent,
            "parts": plan.parts.iter().map(|p| part(*p)).collect::<Vec<_>>(),
            "new": copy.agent, "now": plan.now,
        },
        "skills": skills.collect::<Vec<_>>(),
        "routines": routines.collect::<Vec<_>>(),
        "todo": plan.todo.iter().map(|t| todo(*t, place)).collect::<Vec<_>>(),
        "nothing_to_do": plan.nothing_to_do(),
        "stamp": plan.stamp,
    }))
}

pub(super) fn received(got: &Received, name: &str, place: &str) -> Value {
    let unfinished: Vec<String> = got
        .unfinished
        .iter()
        .map(|part| match part {
            Unfinished::Agent(name) => format!("the agent {name}"),
            Unfinished::Skill(name) => format!("the skill {name}"),
            Unfinished::Routine(name) => format!("the routine {name}"),
        })
        .collect();
    let text = if unfinished.is_empty() {
        let done = if got.plan.agent == Change::New { "is now on" } else { "is up to date on" };
        format!("{name} {done} {place}.")
    } else {
        format!("Not everything was saved on {place}: {}. Copy again to do the rest.", unfinished.join(", "))
    };
    json!({
        "complete": unfinished.is_empty(),
        "text": text,
        "todo": got.plan.todo.iter().map(|t| todo(*t, place)).collect::<Vec<_>>(),
    })
}

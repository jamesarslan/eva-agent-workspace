//! The two tools with which Eva Native looks at the owner's other computers and works there.
mod look;
mod shown;
#[cfg(test)]
mod tests;
mod work;

pub(crate) use shown::{is_from_a_command, is_not_done};

use super::*;
use crate::agent_spaces::OtherComputers;
use eva_approvals::{reason, Step};
use eva_harness::{ApprovalOutcome, ApprovalRequest, Tool, ToolKind};
use eva_machines::other_eva::look::{Found, Look};
use eva_machines::other_eva::work::{Done, News, State, Work};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) const LOOK: &str = "look_on_computer";
pub(crate) const WORK: &str = "work_on_computer";
/// What an agent calls the computer it runs on.
const OWN: &str = "here";
/// One call reads for as long as this while the agent there works.
const READ: Duration = Duration::from_secs(25);
/// Events before the end that are read of a session this chat knows nothing about.
const TAIL: u64 = 600;
const STOPPED: &str = "Stopped.";

/// Asks the person of this chat or session about a step, as it always does, and waits.
pub(crate) type Ask = Arc<dyn Fn(&ApprovalRequest, Step) -> ApprovalOutcome + Send + Sync>;

/// Whether a step goes on now without a question: the mode allows it, or the owner said yes at both
/// computers.
pub(crate) type GoesOn = Arc<dyn Fn(&ApprovalRequest, &Step) -> bool + Send + Sync>;

/// Who uses the tools and where. Made only for the owner's own chats and Work sessions.
#[derive(Clone)]
pub(crate) struct Place {
    pub db: EvaDb,
    /// Who wrote the message, for the activity log.
    pub actor: String,
    pub access: OtherComputers,
    /// Where a result goes that comes later.
    pub origin: Origin,
    pub ask: Ask,
    pub goes_on: GoesOn,
}

#[derive(Clone)]
pub(crate) enum Origin {
    Chat { agent: String, thread: String },
    Work { session: String },
}

/// What an agent may do on other computers in this turn. "Plan first" and an agent that may only
/// read never work there.
pub(crate) fn in_this_turn(chosen: OtherComputers, acts: bool) -> OtherComputers {
    if chosen == OtherComputers::Work && !acts { OtherComputers::Look } else { chosen }
}

/// For a Work session. The tool that works there asks its question itself, because only then the
/// other computer was heard, so the turn must not ask about it too.
pub(crate) fn offer(place: Place) -> Vec<Box<dyn Tool>> {
    all(place, ToolKind::Command, Arc::default())
}

/// For a chat. The one with Eva has no project, and a turn without one offers no tool that acts, so
/// this tool goes as one that reads. `only_reads` is set while a backup model answers.
pub(crate) fn offer_in_chat(place: Place, only_reads: Arc<AtomicBool>) -> Vec<Box<dyn Tool>> {
    all(place, ToolKind::ReadOnly, only_reads)
}

/// Whether an agent in this Work session has another computer to go to. One that another Eva started
/// works only where it is.
pub(crate) fn has_somewhere(db: &EvaDb, session: &str) -> bool {
    !answer::work::from_another_eva(db, session) && !machines(&db.data_dir()).list().is_empty()
}

fn all(place: Place, kind: ToolKind, only_reads: Arc<AtomicBool>) -> Vec<Box<dyn Tool>> {
    // An agent that another Eva started works only where it is.
    let sent_here = matches!(&place.origin, Origin::Work { session } if answer::work::from_another_eva(&place.db, session));
    if place.access == OtherComputers::Off || sent_here || machines(&place.db.data_dir()).list().is_empty() {
        return Vec::new();
    }
    let may_work = place.access == OtherComputers::Work;
    let desk = Arc::new(Desk { computers: Computers::of(&place.db), place, not_done: Arc::default() });
    let mut tools: Vec<Box<dyn Tool>> = vec![Box::new(look::LookOnComputer(Arc::clone(&desk)))];
    if may_work {
        tools.push(Box::new(work::WorkOnComputer { desk, kind, only_reads }));
    }
    tools
}

/// What the card in Chat and in Work says about a call of one of these tools.
pub(crate) struct Card {
    pub title: String,
    /// All that would be sent, so that nothing is allowed unseen.
    pub text: String,
}

/// `None` for every other tool.
pub(crate) fn card(request: &ApprovalRequest) -> Option<Card> {
    let what = match request.tool_name.as_str() {
        LOOK => "Look at",
        WORK => "Work on",
        _ => return None,
    };
    let place = request.arguments["computer"].as_str().unwrap_or("another computer");
    let place = match place.split_whitespace().collect::<Vec<_>>().join(" ") {
        own if own.eq_ignore_ascii_case(OWN) => HERE.to_string(),
        name => name,
    };
    Some(Card { title: format!("{what} {place}"), text: shown::arguments(&request.arguments) })
}

/// The way out stands on the card, because no choice in the chat changes it.
const ASKS_THERE: &str = "Eva asks before she works on another computer. “Works freely” on the page Computers changes that.";

/// Why the person is asked about work on another computer: all the reasons, of both computers,
/// because one yes counts for all of them. That it is another computer stands in the title.
pub(crate) fn why(tool: &str, step: &Step) -> Option<String> {
    let reasons = step.findings.iter().map(|finding| finding.reason);
    let said: Vec<_> = reasons.filter(|reason| !matches!(*reason, reason::REMOTE | reason::EVERY_TIME)).collect();
    (tool == WORK).then(|| if said.is_empty() { ASKS_THERE.into() } else { said.join(" ") })
}

/// The computer that a call is about.
enum To {
    Here,
    There(MachineSummary),
}

impl To {
    fn name(&self) -> &str {
        match self {
            Self::Here => HERE,
            Self::There(m) => &m.label,
        }
    }

    fn target(&self) -> &str {
        match self {
            Self::Here => late::HERE_TARGET,
            Self::There(m) => &m.target,
        }
    }
}

/// What both tools of one turn share.
struct Desk {
    place: Place,
    computers: Computers,
    /// Calls that nobody said yes to in this turn, with what the agent heard. It hears the same
    /// when it repeats one, and the person is not asked again.
    not_done: Arc<Mutex<HashMap<String, String>>>,
}

impl Desk {
    fn freely(&self, freely: Freely) -> Self {
        Self { place: self.place.clone(), computers: Computers { freely, ..self.computers.clone() }, not_done: Arc::clone(&self.not_done) }
    }

    /// One of the saved names, or this computer. Never an address.
    fn to(&self, args: &Value) -> Result<To, String> {
        let name = text(args, "computer").unwrap_or_default();
        if name.eq_ignore_ascii_case(OWN) || name.eq_ignore_ascii_case(HERE) {
            return Ok(To::Here);
        }
        let saved = machines(&self.place.db.data_dir());
        names::by_name(&saved, name).map(To::There).ok_or_else(|| {
            let names: Vec<String> = saved.list().into_iter().map(|m| m.label).collect();
            format!("There is no saved computer with the name \"{name}\". The names are: {}, and {OWN} for this computer.", names.join(", "))
        })
    }

    /// A tool is not async. What it starts runs elsewhere, so nothing is lost when this ends.
    fn wait<T, E: std::convert::From<Stopped>>(&self, stop: &AtomicBool, work: impl Future<Output = Result<T, E>>) -> Result<T, E> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
        let stopped = async {
            while !stop.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
        };
        let runtime = runtime.map_err(|_| Stopped("Eva could not do this now. Try again."))?;
        let done = runtime.block_on(async {
            tokio::select! {
                done = work => done,
                () = stopped => Err(Stopped(STOPPED).into()),
            }
        });
        // A request that is on its way goes on, and nobody waits for it here.
        runtime.shutdown_background();
        done
    }

    async fn look(&self, to: &To, ask: Look) -> Result<Found, String> {
        let found = match to {
            To::Here => self.computers.look_here(&ask).await,
            To::There(m) => self.computers.look(m, &ask).await,
        };
        found.map_err(|refused| refused.text)
    }

    async fn work(&self, to: &To, ask: &Work) -> Result<Done, Refused> {
        match to {
            To::Here => self.computers.work_here(ask, &self.place.actor).await,
            To::There(m) => self.computers.work(m, ask, &self.place.actor).await,
        }
    }

    /// Something that must not happen twice. When the connection breaks it is asked again with the
    /// same ticket, and so it is when the agent repeats the same request later.
    async fn once(&self, to: &To, ask: impl Fn(String) -> Work) -> Result<Done, Refused> {
        let kept = &self.place.db.computers.here;
        let request = format!("{} {}", to.target(), json!(ask(String::new())));
        let ask = ask(kept.ticket(&request));
        let mut done = self.work(to, &ask).await;
        if done.as_ref().is_err_and(in_doubt) {
            done = self.work(to, &ask).await;
        }
        if !done.as_ref().is_err_and(in_doubt) {
            kept.settled(&request);
        }
        done
    }

    /// The session that is meant: the one that was named, or the only one this chat works with.
    fn session(&self, to: &To, args: &Value) -> Result<String, String> {
        if let Some(id) = text(args, "session") {
            return Ok(id.to_string());
        }
        let mut open = late::open(&self.place.db, &self.place.origin, to.target());
        match open.len() {
            1 => Ok(open.remove(0)),
            0 => Err(format!("This chat has no session on {}. Name one in session: look_on_computer with what=running lists them.", to.name())),
            _ => Err(format!("This chat has several sessions on {}: {}. Name one in session, or ask the person which one.", to.name(), open.join(", "))),
        }
    }

    async fn news(&self, to: &To, id: &str, after: u64, wait: u32) -> Result<News, String> {
        match self.work(to, &Work::SessionRead { id: id.into(), after, wait }).await {
            Ok(Done::News(news)) => Ok(news),
            Ok(_) => unreachable!("an answer fits its request"),
            Err(refused) => {
                if refused.code == "gone" {
                    late::ended(&self.place.db, &self.place.origin, to.target(), id);
                }
                Err(refused.text)
            }
        }
    }

    /// What is new in a session, and until the agent is done or somebody has to answer.
    async fn read(&self, to: &To, id: &str, time: Duration) -> Result<News, String> {
        let known = late::reading(&self.place.db, &self.place.origin, to.target(), id);
        let from = match known {
            Some(number) => number,
            None => self.tail(to, id).await?,
        };
        let mut news = self.read_on(to, id, from, time).await?;
        if news.events.is_empty() && known.is_some() {
            // The chat asks once more about something it read already.
            let from = self.tail(to, id).await?;
            news = self.read_on(to, id, from, Duration::ZERO).await?;
        }
        let (db, origin) = (&self.place.db, &self.place.origin);
        if !matches!(news.state, State::Starting | State::Running) {
            // The page would still say that the agent works.
            self.computers.look_again_soon(to.target());
        }
        match news.state {
            State::Idle => late::was_read(db, origin, to.target(), id, news.number),
            State::Ended => late::ended(db, origin, to.target(), id),
            State::NeedsYou => late::waits_for_somebody(db, origin, to.target(), id),
            State::Starting | State::Running => {}
        }
        Ok(news)
    }

    async fn tail(&self, to: &To, id: &str) -> Result<u64, String> {
        Ok(self.news(to, id, u64::MAX, 0).await?.number.saturating_sub(TAIL))
    }

    async fn read_on(&self, to: &To, id: &str, from: u64, time: Duration) -> Result<News, String> {
        let until = Instant::now() + time;
        let (mut all, mut after, mut wait) = (Vec::new(), from, 0);
        loop {
            let news = self.news(to, id, after, wait).await?;
            after = news.number;
            all.extend(news.events);
            let left = until.saturating_duration_since(Instant::now()).as_secs() as u32;
            let works = matches!(news.state, State::Starting | State::Running);
            if !news.more && (!works || left == 0) {
                return Ok(News { events: all, ..news });
            }
            wait = if news.more { 0 } else { left };
        }
    }
}

/// Why a wait ended without an answer.
struct Stopped(&'static str);

impl std::convert::From<Stopped> for String {
    fn from(stopped: Stopped) -> Self {
        stopped.0.into()
    }
}

impl std::convert::From<Stopped> for Refused {
    fn from(stopped: Stopped) -> Self {
        Self::new(StatusCode::CONFLICT, "stopped", stopped.0)
    }
}

fn in_doubt(refused: &Refused) -> bool {
    refused.text.ends_with(DOUBT)
}

/// A text of the call. Empty is the same as left out.
fn text<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args[name].as_str().map(str::trim).filter(|text| !text.is_empty())
}

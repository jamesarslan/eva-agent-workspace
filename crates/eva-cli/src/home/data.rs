//! What the home screen lists, read from the running Eva.

use crate::chat::api::{encode, text, ChatApi, Refusal};
use crate::chat::since_text;
use crate::chat::talk::{agents, projects, recent, Agent, Project, Recent};
use crate::work_cmd::attach::agent_name;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// Chats the home screen reads, and rows a part of the list shows before "all".
pub(super) const CHATS: usize = 100;
const SHOWN: usize = 5;
const LOOK_AGAIN: Duration = Duration::from_secs(3);
/// The same for other computers.
const LOOK_REMOTE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Needs,
    AtWork,
    Recent,
    Agents,
    Projects,
    Computers,
}

impl Part {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Needs => "Needs you",
            Self::AtWork => "At work",
            Self::Recent => "Recent",
            Self::Agents => "Agents",
            Self::Projects => "Projects",
            Self::Computers => "Computers",
        }
    }

    /// Its names stand in one row until one of them is chosen.
    pub(super) fn folds(self) -> bool {
        matches!(self, Self::Agents | Self::Projects)
    }
}

/// What Enter opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Agent(String),
    Chat { agent: String, thread: String },
    Work(String),
    Project(String),
    Computer(String),
    /// A page only the web app has.
    Page(&'static str),
    /// Everything of one part, to choose from.
    All(Part),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) part: Part,
    pub(super) target: Target,
    pub(super) label: String,
    pub(super) detail: String,
}

impl Row {
    fn new(part: Part, target: Target, label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self { part, target, label: label.into(), detail: detail.into() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Work {
    pub(crate) id: String,
    pub(crate) title: String,
    /// Project id.
    pub(crate) project: String,
    pub(crate) project_name: String,
    /// Working folder of the session, when known.
    pub(crate) cwd: String,
    /// What it is doing, in words.
    pub(crate) state: String,
    pub(crate) created: String,
    /// Only a terminal wrote into it so far.
    terminal: bool,
    pub(crate) updated: String,
    pub(crate) archived: bool,
    pub(crate) model: String,
    /// Which program works, and how far its plan is.
    with: String,
    plan: String,
}

impl Work {
    /// Only a terminal wrote into it so far, so it goes on in one.
    pub(crate) fn of_terminal(&self) -> bool {
        self.terminal || [TERMINAL_CHAT, IN_TERMINAL].contains(&self.state.as_str())
    }

    pub(crate) fn running(&self) -> bool {
        self.state == "working"
    }

    pub(crate) fn waiting(&self) -> bool {
        self.state == "needs you"
    }

    pub(crate) fn live_work(&self) -> bool {
        self.running() || self.waiting()
    }

    pub(crate) fn detail(&self) -> String {
        joined(&[&self.state, &self.project_name, &since_text(&self.updated)])
    }
}

pub(crate) use crate::base::joined;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct RemoteSession {
    pub(super) id: String,
    pub(super) agent: String,
    pub(super) project: String,
    pub(super) state: String,
    pub(super) title: String,
}

/// Another computer that this Eva knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Computer {
    pub(super) name: String,
    pub(super) address: String,
    pub(super) answered_at: String,
    pub(super) problem: String,
    /// It answered, or it is known why not.
    pub(super) loaded: bool,
    pub(super) needs_you: u64,
    pub(super) sessions: Vec<RemoteSession>,
    pub(super) running: usize,
}

impl Computer {
    pub(super) fn from_card(card: &Value) -> Option<Self> {
        let name = text(card, "name");
        if name.is_empty() {
            return None;
        }
        let overview = card.get("overview").filter(|v| v.is_object());
        let problem = text(&card["problem"], "text").to_string();
        let sessions: Vec<RemoteSession> = overview
            .and_then(|o| o.get("sessions"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|s| RemoteSession {
                id: text(s, "id").into(),
                agent: text(s, "agent").into(),
                project: text(s, "project").into(),
                state: text(s, "state").into(),
                title: text(s, "title").into(),
            })
            .collect();
        let running = sessions.iter().filter(|s| matches!(s.state.as_str(), "running" | "starting")).count();
        let needs_you = overview.and_then(|o| o.get("needs_you")).and_then(Value::as_u64).unwrap_or(0);
        Some(Self {
            name: name.into(),
            address: text(card, "address").into(),
            answered_at: text(card, "answered_at").into(),
            loaded: overview.is_some() || !problem.is_empty(),
            problem,
            needs_you,
            sessions,
            running,
        })
    }

    pub(super) fn detail(&self) -> String {
        let ago = since_text(&self.answered_at);
        if !self.loaded {
            return joined(&["looking…", &ago]);
        }
        if self.needs_you == 0 && self.running == 0 && !self.problem.is_empty() {
            return self.problem.clone();
        }
        let waiting = match self.needs_you {
            0 => String::new(),
            1 => "1 needs you".into(),
            n => format!("{n} need you"),
        };
        let busy = if self.running > 0 { format!("{} at work", self.running) } else { String::new() };
        let rest = if waiting.is_empty() && busy.is_empty() {
            if !self.problem.is_empty() { self.problem.as_str() } else { "quiet" }
        } else {
            ""
        };
        joined(&[&waiting, &busy, rest, &ago])
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Overview {
    needs: Vec<Row>,
    /// Routines and runs that are under way.
    running: Vec<Row>,
    pub(crate) agents: Vec<Agent>,
    pub(crate) chats: Vec<Recent>,
    pub(crate) work: Vec<Work>,
    pub(crate) projects: Vec<Project>,
    pub(super) computers: Vec<Computer>,
}

impl Overview {
    pub(crate) fn load(api: &dyn ChatApi, chats: usize) -> Result<Self, Refusal> {
        let (people, today, work, projects) = thread::scope(|s| {
            let people = s.spawn(|| {
                let list = agents(api)?;
                let chats = recent(api, &list, chats)?;
                Ok::<_, Refusal>((list, chats))
            });
            let today = s.spawn(|| api.get("/api/today"));
            let work = s.spawn(|| api.get("/api/local/work-sessions?activity=true"));
            let projects = projects(api);
            (people.join(), today.join(), work.join(), projects)
        });
        let broken = |_| Refusal::lost("Eva's answer could not be read.".into());
        let (agents, chats) = people.map_err(broken)??;
        let (today, work) = (today.map_err(broken)??, work.map_err(broken)??);
        Ok(Self {
            needs: needs(&today, &work, &agents, &chats),
            running: running(&today),
            agents: agents.into_iter().filter(|a| a.enabled).collect(),
            chats,
            work: rows(&work, "sessions").map(|session| work_session(session, &work["progress"])).collect(),
            projects: projects?.into_iter().filter(|p| p.open).collect(),
            computers: Vec::new(),
        })
    }

    /// One that answered here already keeps its answer.
    pub(super) fn show_computers(&mut self, incoming: Vec<Computer>) {
        self.computers = incoming
            .into_iter()
            .map(|c| match self.computers.iter().find(|old| old.name == c.name && old.loaded && !c.loaded) {
                Some(old) => old.clone(),
                None => c,
            })
            .collect();
    }

    pub(super) fn show_computer(&mut self, card: Computer) {
        match self.computers.iter_mut().find(|c| c.name == card.name) {
            Some(existing) => *existing = card,
            None => self.computers.push(card),
        }
    }

    /// Everything in one part, in its order.
    pub(super) fn part(&self, part: Part) -> Vec<Row> {
        match part {
            Part::Needs => {
                let mut list = self.needs.clone();
                for computer in &self.computers {
                    let mut shown = 0u64;
                    for session in computer.sessions.iter().filter(|s| s.state == "needs_you") {
                        shown += 1;
                        let label = if !session.title.is_empty() {
                            session.title.clone()
                        } else if !session.project.is_empty() {
                            format!("Work in {}", session.project)
                        } else {
                            "Session waits for you".into()
                        };
                        let detail = joined(&["waits for you", &computer.name, &session.project, &session.agent]);
                        list.push(Row::new(Part::Needs, Target::Computer(computer.name.clone()), label, detail));
                    }
                    let extra = computer.needs_you.saturating_sub(shown);
                    if extra > 0 {
                        let label = if extra == 1 {
                            format!("Waiting on {}", computer.name)
                        } else {
                            format!("{extra} waiting on {}", computer.name)
                        };
                        list.push(Row::new(Part::Needs, Target::Computer(computer.name.clone()), label, "asks for your OK"));
                    }
                }
                list
            }
            Part::AtWork => {
                let sessions = self.work.iter().filter(|w| w.running());
                let session = |w: &Work| Row::new(part, Target::Work(w.id.clone()), &w.title, joined(&[&w.project_name, &w.with, &w.plan]));
                sessions.map(session).chain(self.running.iter().cloned()).collect()
            }
            Part::Recent => self.recent(),
            Part::Agents => self.agents.iter().map(|a| Row::new(part, Target::Agent(a.id.clone()), &a.name, &a.role)).collect(),
            Part::Projects => {
                let row = |p: &Project| Row::new(part, Target::Project(p.id.clone()), &p.name, crate::chat::short_folder(&p.folder));
                self.projects.iter().map(row).collect()
            }
            Part::Computers => {
                self.computers.iter().map(|c| Row::new(part, Target::Computer(c.name.clone()), &c.name, c.detail())).collect()
            }
        }
    }

    /// Chats and Work sessions that nobody waits for, the newest first.
    fn recent(&self) -> Vec<Row> {
        let waits = |target: &Target| self.needs.iter().any(|row| row.target == *target);
        let chats = self.chats.iter().map(|c| {
            let target = Target::Chat { agent: c.agent.clone(), thread: c.id.clone() };
            (&c.updated, target, &c.title, format!("chat with {}", c.agent_name))
        });
        let work = self.work.iter().filter(|w| !w.running()).map(|w| {
            let place = if w.project_name.is_empty() { "Work".to_string() } else { format!("Work in {}", w.project_name) };
            (&w.updated, Target::Work(w.id.clone()), &w.title, joined(&[&place, &w.state]))
        });
        let mut all: Vec<_> = chats.chain(work).filter(|(_, target, ..)| !waits(target)).collect();
        let at = |time: &str| chrono::DateTime::parse_from_rfc3339(time.trim()).map_or(0, |t| t.timestamp_millis());
        all.sort_by_cached_key(|(time, ..)| std::cmp::Reverse(at(time)));
        let row = |(time, target, title, about): &(&String, Target, &String, String)| {
            // Between equal names the time tells which one it is, so it is never what is cut off.
            Row::new(Part::Recent, target.clone(), title.as_str(), joined(&[&since_text(time), about]))
        };
        all.iter().map(row).collect()
    }

    pub(super) fn rows(&self) -> Vec<Row> {
        let mut list = Vec::new();
        for part in [Part::Needs, Part::AtWork, Part::Recent, Part::Agents, Part::Projects, Part::Computers] {
            let all = self.part(part);
            // "1 more" would take the row the last one needs. What waits for the person is there whole.
            let shown = if all.len() > SHOWN + 1 && part != Part::Needs { SHOWN } else { all.len() };
            let more = (shown < all.len()).then(|| Row::new(part, Target::All(part), format!("All {}", all.len()), ""));
            list.extend(all.into_iter().take(shown).chain(more));
        }
        list
    }

    pub(super) fn part_names(&self, part: Part) -> impl Iterator<Item = &str> {
        let agents = self.agents.iter().filter(move |_| part == Part::Agents).map(|a| a.name.as_str());
        agents.chain(self.projects.iter().filter(move |_| part == Part::Projects).map(|p| p.name.as_str()))
    }

    pub(super) fn at_work(&self) -> usize {
        self.work.iter().filter(|w| w.running()).count()
            + self.running.len()
            + self.computers.iter().map(|c| c.running).sum::<usize>()
    }
}

fn rows<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// Routines and runs that are under way now.
fn running(today: &Value) -> Vec<Row> {
    let routines = rows(today, "routine_runs").filter(|run| text(run, "outcome") == "running");
    let routines = routines.map(|run| Row::new(Part::AtWork, Target::Page("#/routines"), text(run, "name"), "routine"));
    let runs = rows(today, "runs").filter(|run| text(run, "state") == "running" && text(run, "status").is_empty());
    let run = |run: &Value| Row::new(Part::AtWork, Target::Page("#/runs"), text(run, "id"), joined(&["run", text(run, "stage")]));
    routines.chain(runs.map(run)).collect()
}

/// A chat of `eva` in a folder that no terminal has open, and one that is open in a terminal.
const TERMINAL_CHAT: &str = "terminal chat";
const IN_TERMINAL: &str = "in a terminal";

fn work_session(s: &Value, plans: &Value) -> Work {
    let terminal = s["open_in_terminal"] == true || text(s, "kept_by") == "terminal";
    let state = match text(s, "status") {
        _ if s["open_in_terminal"] == true => IN_TERMINAL,
        "running" | "starting" => "working",
        "needs_you" => "needs you",
        "idle" | "done" => "done",
        "interrupted" => "stopped",
        other => other,
    };
    let title = text(s, "title");
    let plan = &plans[text(s, "id")];
    Work {
        id: text(s, "id").into(),
        title: if title.is_empty() { "Work session".into() } else { title.into() },
        project: text(s, "project_id").into(),
        project_name: text(s, "project_name").into(),
        cwd: text(s, "cwd").into(),
        state: state.into(),
        created: text(s, "created_at").into(),
        terminal,
        updated: text(s, "updated_at").into(),
        archived: s["archived"] == true,
        model: text(s, "current_model").into(),
        with: agent_name(text(s, "harness")).into(),
        plan: match (plan["done"].as_u64(), plan["total"].as_u64()) {
            (Some(done), Some(all)) if all > 0 => format!("step {} of {all}", (done + 1).min(all)),
            _ => String::new(),
        },
    }
}

/// Everything that waits for a decision or an answer.
fn needs(today: &Value, work: &Value, agents: &[Agent], chats: &[Recent]) -> Vec<Row> {
    let mut list = Vec::new();
    for item in rows(work, "needs_you") {
        let about = ["summary", "text", "title"].iter().map(|k| text(item, k)).find(|t| !t.is_empty());
        let kind = if text(item, "kind") == "question" { "question" } else { "asks for your OK" };
        let of_session = rows(work, "sessions").find(|s| text(s, "id") == text(item, "session_id")).map_or("", |s| text(s, "title"));
        list.push(Row::new(
            Part::Needs,
            Target::Work(text(item, "session_id").into()),
            // It does not run yet.
            about.map_or("A Work session waits for you", |about| about.strip_prefix("Running ").unwrap_or(about)),
            joined(&[kind, of_session, text(item, "project_name")]),
        ));
    }
    let mut in_chats = 0;
    for (key, kind) in [("approval_threads", "asks for your OK"), ("question_threads", "question")] {
        for item in rows(today, key) {
            let (agent, thread) = (text(item, "dot_id"), text(item, "thread_id"));
            if key == "approval_threads" {
                in_chats += item.get("count").and_then(Value::as_u64).unwrap_or(1);
            }
            let title = chats.iter().find(|c| c.id == thread).map_or("A chat", |c| &c.title);
            let name = agents.iter().find(|a| a.id == agent).map_or(agent, |a| &a.name);
            let target = Target::Chat { agent: agent.into(), thread: thread.into() };
            list.push(Row::new(Part::Needs, target, title, format!("{kind} · {name}")));
        }
    }
    let other = today.get("pending").and_then(Value::as_u64).unwrap_or(0).saturating_sub(in_chats);
    if other > 0 {
        let label = if other == 1 { "Another request waits".to_string() } else { format!("{other} other requests wait") };
        list.push(Row::new(Part::Needs, Target::Page("#/today"), label, "opens in the web app"));
    }
    list
}

/// The other computers with what they said last. Nobody is asked anew.
pub(super) fn computers(api: &dyn ChatApi) -> Vec<Computer> {
    let Ok(body) = api.get("/api/local/other-evas") else { return Vec::new() };
    rows(&body, "computers").filter_map(Computer::from_card).collect()
}

/// `soft`: the running Eva asks only a computer where its owner had it look for Eva, and not again
/// within minutes.
fn ask_computer(api: &dyn ChatApi, name: &str) -> Option<Computer> {
    let card = api.post(&format!("/api/local/other-evas/{}", encode(name)), &json!({ "soft": true })).ok()?;
    Computer::from_card(&card)
}

pub(super) enum Update {
    Overview(Result<Overview, Refusal>),
    Computers(Vec<Computer>),
    Computer(Computer),
}

/// Reads the lists again and again while the home screen is open. A computer that is slow or away
/// keeps nobody waiting.
pub(super) struct News {
    news: Receiver<Update>,
    _open: [Sender<()>; 2],
}

impl News {
    pub(super) fn start(api: Arc<dyn ChatApi>) -> Self {
        let (tx, news) = channel();
        let (open, closed) = channel::<()>();
        let (still_open, all_closed) = channel::<()>();
        let (here, there) = (Arc::clone(&api), tx.clone());
        thread::spawn(move || loop {
            let over = there.send(Update::Overview(Overview::load(here.as_ref(), CHATS))).is_err();
            if over || closed.recv_timeout(LOOK_AGAIN) != Err(RecvTimeoutError::Timeout) {
                return;
            }
        });
        thread::spawn(move || {
            let mut asked: HashMap<String, thread::JoinHandle<()>> = HashMap::new();
            loop {
                let all = computers(api.as_ref());
                let names: Vec<String> = all.iter().map(|computer| computer.name.clone()).collect();
                if !all.is_empty() && tx.send(Update::Computers(all)).is_err() {
                    return;
                }
                for name in names {
                    if asked.get(&name).is_none_or(thread::JoinHandle::is_finished) {
                        let (api, tx, of) = (Arc::clone(&api), tx.clone(), name.clone());
                        let one = thread::spawn(move || {
                            if let Some(card) = ask_computer(api.as_ref(), &of) {
                                let _ = tx.send(Update::Computer(card));
                            }
                        });
                        asked.insert(name, one);
                    }
                }
                if all_closed.recv_timeout(LOOK_REMOTE) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
        Self { news, _open: [open, still_open] }
    }

    pub(super) fn drain(&self) -> Vec<Update> {
        self.news.try_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::fake::FakeEva;
    use serde_json::json;

    impl Overview {
        /// Work sessions that are under way.
        pub(crate) fn with_work(titles: &[&str]) -> Self {
            let session = |(n, title): (usize, &&str)| {
                let id = format!("ws_{n}");
                let plans = json!({ id.clone(): { "done": 1, "total": 5 } });
                work_session(&json!({ "id": id, "title": title, "status": "running", "project_name": "demo-repo", "harness": "eva" }), &plans)
            };
            Self { work: titles.iter().enumerate().map(session).collect(), ..Self::default() }
        }
    }

    #[test]
    fn what_needs_you_comes_first_and_every_row_opens_something() {
        let rows = Overview::load(&FakeEva::new(true), CHATS).unwrap().rows();
        let needs: Vec<_> = rows.iter().filter(|r| r.part == Part::Needs).map(|r| (r.label.as_str(), r.detail.as_str(), &r.target)).collect();
        assert_eq!(needs, [
            ("Which branch?", "question · Tidy the notes · demo-repo", &Target::Work("ws_2".into())),
            ("Write shop.txt", "asks for your OK · Eva", &Target::Chat { agent: "eva".into(), thread: "11112222-aaaa".into() }),
            // Two requests wait, and one of them belongs to no chat.
            ("Another request waits", "opens in the web app", &Target::Page("#/today")),
        ]);
        assert!(rows[..3].iter().all(|r| r.part == Part::Needs));
        let agents: Vec<_> = rows.iter().filter(|r| r.part == Part::Agents).map(|r| r.label.as_str()).collect();
        assert_eq!(agents, ["Eva", "Scout"], "an agent that is turned off is not offered");
        assert!(rows.iter().any(|r| r.part == Part::Projects && r.label == "demo-repo"));
        assert!(rows.iter().filter(|r| r.part == Part::Recent).all(|r| needs.iter().all(|(_, _, target)| **target != r.target)), "nothing stands twice");
    }

    #[test]
    fn a_chat_of_a_terminal_goes_on_in_a_terminal_until_eva_works_on_it() {
        let row = |more: Value| {
            let mut row = serde_json::json!({"id": "ws_1", "title": "Repair the sum", "status": "interrupted"});
            row.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            work_session(&row, &Value::Null)
        };
        let states = [
            row(serde_json::json!({"status": "done", "kept_by": "terminal"})),
            row(serde_json::json!({"kept_by": "terminal"})),
            row(serde_json::json!({"kept_by": "terminal", "open_in_terminal": true})),
            row(serde_json::json!({})),
        ];
        assert_eq!(
            states.each_ref().map(|work| (work.state.as_str(), work.of_terminal())),
            [("done", true), ("stopped", true), ("in a terminal", true), ("stopped", false)]
        );
    }

    #[test]
    fn a_long_part_ends_with_a_row_for_all_of_it() {
        let work = |n: usize| Work { id: format!("ws_{n}"), title: format!("Job {n}"), state: "done".into(), ..Work::default() };
        let count = |n: usize| Overview { work: (0..n).map(work).collect(), ..Overview::default() }.rows();
        assert_eq!(count(6).len(), 6);
        let rows = count(7);
        assert_eq!((rows.len(), rows[5].label.as_str(), &rows[5].target), (6, "All 7", &Target::All(Part::Recent)));
    }

    #[test]
    fn chats_and_work_are_one_list_by_time_and_each_row_begins_with_it() {
        let time = |minutes: i64| (chrono::Utc::now() - chrono::Duration::minutes(minutes)).to_rfc3339();
        let work = |id: &str, title: &str, minutes| Work { id: id.into(), title: title.into(), project_name: "demo-repo".into(), state: "done".into(), updated: time(minutes), ..Work::default() };
        let chat = Recent { id: "c".into(), title: "Weekly plan".into(), agent: "eva".into(), agent_name: "Eva".into(), project: String::new(), updated: time(40) };
        let all = Overview { work: vec![work("a", "Prices", 90), work("b", "Prices", 5)], chats: vec![chat], ..Overview::default() };
        let rows: Vec<(String, String)> = all.rows().into_iter().map(|row| (row.label, row.detail)).collect();
        let ago = |minutes| since_text(&time(minutes));
        assert_eq!(rows, [
            ("Prices".into(), format!("{} · Work in demo-repo · done", ago(5))),
            ("Weekly plan".into(), format!("{} · chat with Eva", ago(40))),
            ("Prices".into(), format!("{} · Work in demo-repo · done", ago(90))),
        ]);
    }

    #[test]
    fn routines_and_runs_are_at_work_while_they_run() {
        let today = json!({
            "routine_runs": [{ "id": "1", "name": "Nightly report", "outcome": "running" }, { "id": "2", "name": "Old", "outcome": "done" }],
            "runs": [{ "id": "demo-1", "state": "running", "stage": "build" }, { "id": "demo-2", "state": "running", "status": "queued", "stage": "" }, { "id": "demo-3", "state": "done", "stage": "" }],
        });
        let all = Overview { running: running(&today), ..Overview::with_work(&["Repair the sum"]) };
        let rows: Vec<(String, String)> = all.part(Part::AtWork).into_iter().map(|row| (row.label, row.detail)).collect();
        assert_eq!(all.at_work(), 3);
        assert_eq!(rows, [
            ("Repair the sum".into(), "demo-repo · Eva Native · step 2 of 5".into()),
            ("Nightly report".into(), "routine".to_string()),
            ("demo-1".into(), "run · build".into()),
        ]);
    }

    #[test]
    fn other_computers_show_a_row_each_and_waiting_questions_under_needs_you_without_blocking() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Instant;

        struct RemoteEva {
            inner: FakeEva,
            release_slow: Arc<AtomicBool>,
        }
        impl ChatApi for RemoteEva {
            fn base_url(&self) -> String {
                self.inner.base_url()
            }
            fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), Refusal> {
                if method == "GET" && path == "/api/local/other-evas" {
                    return Ok((200, json!({
                        "computers": [
                            { "name": "gpu-box", "address": "user@192.0.2.10" },
                            { "name": "slow-box", "address": "user@192.0.2.11" },
                        ]
                    })));
                }
                if method == "POST" && path == "/api/local/other-evas/gpu-box" {
                    return Ok((200, json!({
                        "name": "gpu-box",
                        "address": "user@192.0.2.10",
                        "overview": {
                            "needs_you": 2,
                            "sessions": [
                                { "id": "ws_9", "agent": "Eva Native", "project": "demo-repo", "state": "needs_you", "title": "Fix parser" }
                            ]
                        }
                    })));
                }
                if method == "POST" && path == "/api/local/other-evas/slow-box" {
                    while !self.release_slow.load(Ordering::Relaxed) {
                        thread::sleep(Duration::from_millis(5));
                    }
                    return Ok((200, json!({
                        "name": "slow-box",
                        "address": "user@192.0.2.11",
                        "overview": { "needs_you": 0, "sessions": [] }
                    })));
                }
                self.inner.send(method, path, headers, body)
            }
            fn stream(&self, path: &str, headers: &[(&str, &str)], body: &Value) -> Result<crate::chat::api::Stream, Refusal> {
                self.inner.stream(path, headers, body)
            }
        }

        let release = Arc::new(AtomicBool::new(false));
        let api = Arc::new(RemoteEva { inner: FakeEva::new(false), release_slow: Arc::clone(&release) });
        let started = Instant::now();
        let news = News::start(api);
        let mut overview = Overview::default();
        let mut got_local = false;
        let mut got_gpu = false;
        while !(got_local && got_gpu) && started.elapsed() < Duration::from_secs(2) {
            for update in news.drain() {
                match update {
                    Update::Overview(Ok(mut next)) => {
                        next.computers = std::mem::take(&mut overview.computers);
                        overview = next;
                        got_local = true;
                    }
                    Update::Overview(Err(_)) => {}
                    Update::Computers(list) => overview.show_computers(list),
                    Update::Computer(card) => {
                        if card.name == "gpu-box" {
                            got_gpu = true;
                        }
                        overview.show_computer(card);
                    }
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(got_local && got_gpu, "local overview and fast computer arrive while slow-box is still blocked");

        let needs: Vec<_> = overview.part(Part::Needs).into_iter().map(|r| (r.label, r.detail)).collect();
        assert!(needs.iter().any(|(l, d)| l == "Fix parser" && d.contains("gpu-box")), "{needs:?}");
        assert!(needs.iter().any(|(l, _)| l == "Waiting on gpu-box"), "extra needs_you count is shown too: {needs:?}");

        let comps: Vec<_> = overview.part(Part::Computers).into_iter().map(|r| (r.label, r.detail)).collect();
        assert_eq!(comps, [
            ("gpu-box".into(), "2 need you".into()),
            ("slow-box".into(), "looking…".into()),
        ]);

        // Once slow-box answers, its row updates in place.
        release.store(true, Ordering::Relaxed);
        let wait_slow = Instant::now();
        while wait_slow.elapsed() < Duration::from_secs(2) {
            for update in news.drain() {
                if let Update::Computer(card) = update {
                    overview.show_computer(card);
                }
            }
            if overview.computers.iter().any(|c| c.name == "slow-box" && c.loaded) {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let comps: Vec<_> = overview.part(Part::Computers).into_iter().map(|r| (r.label, r.detail)).collect();
        assert_eq!(comps[1], ("slow-box".into(), "quiet".into()));
    }
}

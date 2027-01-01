//! The chats of this Eva, read and written by its owner from another computer. A message from there
//! is that of somebody who is not at this computer: every change and command asks, and its turn gets
//! no tools for further computers.
use super::{news, tickets};
use crate::approvals_exec::{decide, Decided, Decider};
use crate::chat_live::so_far;
use crate::db::{ApprovalCard, ChatMessage, EvaDb, CHAT_BUSY, CHAT_CHANGED};
use crate::other_evas::answer::ACTOR;
use crate::other_evas::here::Here;
use crate::other_evas::overview;
use crate::{activity, agent_spaces, chat_route, projects, AppState};
use eva_harness::{QuestionAnswer, QuestionBatch};
use eva_machines::other_eva::work::{
    fit_waiting, ChatPlace, ChatPlaces, ChatWhy, Chats, Done, Empty, Event, EventKind, News, No, Row, RowKind, Started, State, Waiting, Work, MAX_EVENT, MAX_EVENTS, MAX_NEWS, MAX_ROWS,
};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::time::Duration;
use tokio::time::Instant;

mod mine;
pub(in crate::other_evas) use mine::Mine;
#[cfg(test)]
mod tests;

/// How often a reader who waits hears of something new, in a list and in a chat.
const LIST: Duration = Duration::from_secs(1);
const CHAT: Duration = Duration::from_millis(500);
/// While an agent works, its end can fall between two questions of the reader. Then the next one is
/// not far.
const WORKING: u32 = 5;
/// Messages of a chat that is opened, as on the page here.
const FIRST: usize = 60;
/// Chats that are looked at for the list.
const LOOKED_AT: usize = 500;
/// The two answers to a step that waits.
const ALLOW: &str = "allow";
const DENY: &str = "deny";

fn app(here: &Here) -> Result<&AppState, No> {
    here.st.as_deref().ok_or(No::Failed)
}

/// Work on the database, away from the async threads.
async fn aside<T: Send + 'static>(here: &Here, work: impl FnOnce(&Here) -> Result<T, No> + Send + 'static) -> Result<T, No> {
    let here = here.clone();
    tokio::task::spawn_blocking(move || work(&here)).await.unwrap_or(Err(No::Failed))
}

fn failed<E>(_: E) -> No {
    No::Failed
}

/// Tells whether anybody wrote into the database since the last look, without reading any of it.
struct Watch(Connection, i64);

impl Watch {
    fn new(db: &EvaDb) -> Result<Self, No> {
        let conn = db.open_conn().map_err(failed)?;
        let now = Self::now(&conn);
        Ok(Self(conn, now))
    }

    fn now(conn: &Connection) -> i64 {
        conn.query_row("PRAGMA data_version", [], |r| r.get(0)).unwrap_or_default()
    }

    fn changed(&mut self) -> bool {
        let before = std::mem::replace(&mut self.1, Self::now(&self.0));
        before != self.1
    }
}

pub(super) async fn answer(here: &Here, actor: &str, ask: Work) -> Result<Done, No> {
    match ask {
        Work::ModelMenu { agent, id } => aside(here, move |here| {
            let thread = id.map(|id| chat(here, &agent, &id)).transpose()?;
            crate::local::menu::peer::menu(app(here)?, &agent, thread.as_ref())
        }).await.map(Done::Models),
        Work::ChatsList { seen, wait } => list(here, seen, wait).await.map(Done::Chats),
        Work::ChatRead { agent, id, before: Some(before), with_project, .. } => {
            aside(here, move |here| earlier(here, &agent, &id, before, with_project)).await.map(Done::News)
        }
        Work::ChatRead { agent, id, after, wait, seen, with_project, .. } => read(here, agent, id, after, wait, seen, with_project).await.map(Done::News),
        Work::ChatPlaces { agent, model } => aside(here, move |here| places(here, &agent, model.as_deref())).await.map(Done::ChatPlaces),
        Work::ChatAttach { agent, id, project, after } if actor == ACTOR => {
            aside(here, move |here| attach(here, &agent, &id, &project, after)).await.map(|()| Done::Ok(Empty {}))
        }
        ask @ Work::ChatSay { .. } => say(here, actor, ask).await.map(Done::Started),
        Work::ChatAnswer { agent, id, request, answer } => reply(here, actor, agent, id, request, answer).await.map(|()| Done::Ok(Empty {})),
        Work::ChatStop { agent, id } => stop(here, agent, id).await.map(|()| Done::Ok(Empty {})),
        _ => Err(No::Failed),
    }
}

async fn list(here: &Here, seen: Option<String>, wait: u32) -> Result<Chats, No> {
    let until = Instant::now() + Duration::from_secs(wait.into());
    let mut watch = Watch::new(&here.db)?;
    let asked = |here: &Here| app(here).map(|st| st.questions.pending_threads());
    let mut questions = asked(here)?;
    loop {
        let found = aside(here, all).await?;
        if seen.as_ref() != Some(&found.mark) {
            return Ok(found);
        }
        if Instant::now() >= until {
            // The mark says it all, so the list does not travel again every few seconds.
            return Ok(Chats { rows: Vec::new(), ..found });
        }
        loop {
            tokio::time::sleep_until(until.min(Instant::now() + LIST)).await;
            // A question is only in memory.
            let now = asked(here)?;
            if watch.changed() || now != questions || Instant::now() >= until {
                questions = now;
                break;
            }
        }
    }
}

/// Keep the inputs to the badge with the rows. Reading them again could give an idle
/// row a new mark while the caller waits for the question that changed it.
struct ChatRows {
    rows: Vec<(Row, Option<String>)>,
    approvals: u64,
    questions: Vec<Value>,
}

fn scrub(db: &EvaDb, text: &str) -> String {
    if text.is_empty() { String::new() } else { db.secrets_vault.scrub_output(text) }
}

fn scrub_row(db: &EvaDb, row: &mut Row) {
    (row.title, row.project, row.agent) = (scrub(db, &row.title), scrub(db, &row.project), scrub(db, &row.agent));
}

fn hidden_projects(conn: &Connection) -> Result<HashSet<String>, No> {
    let mut found = conn.prepare("SELECT id FROM projects WHERE shown = 0").map_err(failed)?;
    let rows = found.query_map([], |r| r.get(0)).map_err(failed)?;
    rows.collect::<Result<_, _>>().map_err(failed)
}

/// Every chat and session that somebody may see, with its state and project id.
/// Callers scrub the rows they keep.
fn all_rows(here: &Here, conn: &Connection, limit: Option<usize>) -> Result<ChatRows, No> {
    let st = app(here)?;
    let (approvals, steps) = EvaDb::pending_approval_summary_in(conn).map_err(failed)?;
    let questions = st.questions.pending_threads();
    let waits: HashSet<_> = steps.iter().chain(&questions)
        .filter_map(|t| Some((t["dot_id"].as_str()?.to_string(), t["thread_id"].as_str()?.to_string())))
        .collect();
    let running = activity::all_running_threads();
    let mut rows = chats(conn, limit, &waits, &running)?;
    if !waits.is_empty() || !running.is_empty() {
        for (row, _) in &mut rows {
            let at = (row.agent.clone(), row.id.clone());
            row.state = if waits.contains(&at) {
                State::NeedsYou
            } else if running.contains(&at) {
                State::Running
            } else {
                State::Idle
            };
        }
    }
    let hidden = hidden_projects(conn)?;
    let sessions = here.sessions.list_sessions_in(conn, limit).map_err(failed)?;
    // A session without a project is in a folder of its own; one whose project was deleted stays visible.
    let sessions = sessions.into_iter().filter(|s| !s.archived && s.project_id.as_ref().is_none_or(|id| !hidden.contains(id)));
    let mut last = conn
        .prepare("SELECT created_at FROM work_session_events WHERE session_id=?1 AND kind='user_message' ORDER BY seq DESC LIMIT 1")
        .map_err(failed)?;
    rows.extend(sessions.map(|s| {
        let said = last.query_row([&s.id], |r| r.get(0)).unwrap_or_else(|_| s.updated_at.clone());
        let project_id = s.project_id.clone();
        let row = Row {
            said,
            kind: RowKind::Session,
            agent: overview::agent_of(&s),
            state: news::state(&s.status),
            id: s.id,
            title: s.title,
            project: overview::last_part(&s.project_name),
            updated: s.updated_at,
        };
        (row, project_id)
    }));
    Ok(ChatRows { rows, approvals, questions })
}

fn all(here: &Here) -> Result<Chats, No> {
    let conn = here.db.open_conn().map_err(failed)?;
    peer_list(here, all_rows(here, &conn, Some(LOOKED_AT))?)
}

fn peer_list(here: &Here, ChatRows { rows, approvals, questions }: ChatRows) -> Result<Chats, No> {
    let mut rows: Vec<Row> = rows.into_iter().map(|(row, _)| row).collect();
    let mut more = rows.len().saturating_sub(MAX_ROWS) as u32;
    // What waits for somebody is never the part that is left out.
    rows.sort_by(|a, b| (b.state == State::NeedsYou, &b.said).cmp(&(a.state == State::NeedsYou, &a.said)));
    rows.truncate(MAX_ROWS);
    rows.sort_by(|a, b| b.said.cmp(&a.said));
    let before = rows.len();
    rows.retain(|row| eva_machines::other_eva::id_ok(&row.id));
    more += (before - rows.len()) as u32;
    for row in &mut rows {
        scrub_row(&here.db, row);
    }
    let needs_you = overview::needs_you_with_chats(app(here)?, approvals, &questions).unwrap_or_default();
    let mut hash = DefaultHasher::new();
    (serde_json::to_string(&rows).map_err(failed)?, needs_you, more).hash(&mut hash);
    Ok(Chats { mark: format!("{:016x}", hash.finish()), needs_you, rows, more })
}

fn chat_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<(Row, Option<String>)> {
    let project: String = r.get(3)?;
    Ok((
        Row {
            kind: RowKind::Chat,
            agent: r.get(0)?,
            id: r.get(1)?,
            title: r.get(2)?,
            project: overview::last_part(&project),
            updated: r.get(4)?,
            said: r.get(5)?,
            state: State::Idle,
        },
        r.get(6)?,
    ))
}

/// Chats with something in them, of agents and in projects that the owner did not put away.
fn chats(
    conn: &Connection,
    limit: Option<usize>,
    waits: &HashSet<(String, String)>,
    running: &HashSet<(String, String)>,
) -> Result<Vec<(Row, Option<String>)>, No> {
    // Limit by updated_at first so SQLite only looks up the last user message for kept rows.
    let mut found = conn
        .prepare(
            "SELECT t.dot_id, t.id, t.title, t.project, t.updated_at,
               COALESCE((SELECT m.created_at FROM messages m WHERE m.dot_id=t.dot_id AND m.thread_id=t.id AND m.sender='user'
                         ORDER BY m.id DESC LIMIT 1), t.updated_at),
               t.project_id
             FROM (
               SELECT t.dot_id, t.id, t.title, COALESCE(p.name, '') AS project, t.updated_at, t.project_id
               FROM threads t JOIN dots d ON d.id=t.dot_id
                 LEFT JOIN projects p ON p.id=t.project_id
                 LEFT JOIN agent_settings a ON a.dot_id=t.dot_id
               WHERE t.deleted_at IS NULL AND t.archived_at IS NULL AND d.enabled=1
                 AND COALESCE(p.shown, 1)=1 AND COALESCE(a.archived, 0)=0
                 AND EXISTS (SELECT 1 FROM messages m WHERE m.dot_id=t.dot_id AND m.thread_id=t.id)
               ORDER BY t.updated_at DESC LIMIT ?1
             ) t",
        )
        .map_err(failed)?;
    let cap = limit.map_or(-1i64, |n| n.min(i64::MAX as usize) as i64);
    let rows = found.query_map([cap], chat_row).map_err(failed)?;
    let mut rows = rows.collect::<Result<Vec<_>, _>>().map_err(failed)?;
    // Working and waiting chats are never cut away even when older than the top slice.
    if limit.is_some() && (!waits.is_empty() || !running.is_empty()) {
        let mut one = conn
            .prepare(
                "SELECT t.dot_id, t.id, t.title, COALESCE(p.name, ''), t.updated_at,
                   COALESCE((SELECT m.created_at FROM messages m WHERE m.dot_id=t.dot_id AND m.thread_id=t.id AND m.sender='user'
                             ORDER BY m.id DESC LIMIT 1), t.updated_at),
                   t.project_id
                 FROM threads t JOIN dots d ON d.id=t.dot_id
                   LEFT JOIN projects p ON p.id=t.project_id
                   LEFT JOIN agent_settings a ON a.dot_id=t.dot_id
                 WHERE t.id=?1 AND t.dot_id=?2 AND t.deleted_at IS NULL AND t.archived_at IS NULL
                   AND d.enabled=1 AND COALESCE(p.shown, 1)=1 AND COALESCE(a.archived, 0)=0
                   AND EXISTS (SELECT 1 FROM messages m WHERE m.dot_id=t.dot_id AND m.thread_id=t.id)",
            )
            .map_err(failed)?;
        for (dot, thread) in waits.iter().chain(running.iter()) {
            if !thread.is_empty() && !rows.iter().any(|(r, _)| r.agent == *dot && r.id == *thread) {
                if let Some(entry) = one.query_row([thread, dot], chat_row).optional().map_err(failed)? {
                    rows.push(entry);
                }
            }
        }
    }
    Ok(rows)
}

async fn read(here: &Here, agent: String, id: String, after: u64, wait: u32, seen: Option<String>, with_project: bool) -> Result<News, No> {
    let begun = Instant::now();
    let (dot, thread) = (agent.clone(), id.clone());
    let first = aside(here, move |here| look(here, &dot, &thread, after, with_project)).await?;
    let wait = if first.state == State::Idle { wait } else { wait.min(WORKING) };
    let until = begun + Duration::from_secs(wait.into());
    // What the reader was told last can be over since then.
    let told = seen.is_none_or(|mark| mark == first.mark);
    if first.number != after || !told || wait == 0 {
        return Ok(first);
    }
    let mut watch = Watch::new(&here.db)?;
    loop {
        tokio::time::sleep_until(until.min(Instant::now() + CHAT)).await;
        let over = Instant::now() >= until;
        // The text of an answer is only in memory, and so is a question.
        if !watch.changed() && first.state == State::Idle && !over {
            continue;
        }
        let (dot, thread) = (agent.clone(), id.clone());
        let found = aside(here, move |here| look(here, &dot, &thread, after, with_project)).await?;
        if over || found != first {
            return Ok(found);
        }
    }
}

/// The chat, when it is still there for others.
fn chat(here: &Here, agent: &str, id: &str) -> Result<crate::db::ChatThread, No> {
    let chat = here.db.get_thread(id).map_err(failed)?.filter(|t| t.dot_id == agent).ok_or(No::Gone)?;
    if let Some(project) = &chat.project_id {
        let project = projects::get_project(&here.db, project).map_err(failed)?;
        if project.is_some_and(|p| !p.shown) {
            return Err(No::Gone);
        }
    }
    Ok(chat)
}

fn look(here: &Here, agent: &str, id: &str, after: u64, with_project: bool) -> Result<News, No> {
    let st = app(here)?;
    let thread = chat(here, agent, id)?;
    let plan = with_project && chat_route::previous_model(st, agent, Some(&thread))
        .is_some_and(|(engine, _, _)| engine == "harness");
    let project = with_project.then(|| thread.project_id.unwrap_or_default());
    let changes = match project.as_deref() {
        Some(key) if plan && !key.is_empty() => matches!(
            chat_route::afar_edits(&here.db, crate::config::ChatEngine::Harness, agent, key).map_err(failed)?,
            chat_route::AfarEdits::ProjectTools | chat_route::AfarEdits::WorktreeWrite
        ),
        _ => false,
    };
    let clean = |text: &str| here.db.secrets_vault.scrub_output(text);
    // Before the messages: an answer that is saved in between comes with the next question.
    let running = activity::running_threads(agent).contains(id);
    let mut waiting: Vec<Waiting> = steps(&here.db, agent, id)?.iter().map(|card| step(card, &clean)).collect();
    waiting.extend(st.questions.list_pending(Some(agent), Some(id)).iter().map(|batch| question(batch, &clean)));
    fit_waiting(&mut waiting);
    let state = match running {
        _ if !waiting.is_empty() => State::NeedsYou,
        true => State::Running,
        false => State::Idle,
    };
    // A chat that is opened begins with its last messages.
    let last = here.db.last_message(agent, id, true).map_err(failed)?;
    let mut all = match after {
        0 => here.db.prompt_history(agent, id, FIRST),
        after => here.db.messages_after(agent, id, after.min(i64::MAX as u64) as i64, MAX_EVENTS),
    }
    .map_err(failed)?;
    let (mut events, mut number) = (Vec::new(), after.min(last as u64));
    let mut more = false;
    for message in &mut all {
        let of = said(message, &clean);
        if events.len() + of.len() > MAX_EVENTS && !events.is_empty() {
            more = true;
            break;
        }
        events.extend(of);
        number = message.id.max(0) as u64;
    }
    more |= number < last as u64;
    // Why the last question has no answer stands there as long as it is the last.
    if all.is_empty() {
        all = here.db.prompt_history(agent, id, 1).map_err(failed)?;
    }
    let now = match all.last() {
        // The answer is saved a moment before the agent rests. It is an event by now.
        Some(end) if running && !more && end.sender != "user" => String::new(),
        _ if running => clean(&so_far(agent, id).unwrap_or_default()),
        Some(end) if !more && end.sender == "user" => ending(end.turn_outcome.as_deref()).into(),
        _ => String::new(),
    };
    let start = now.char_indices().rev().nth(MAX_EVENT - 1).map_or(0, |(at, _)| at);
    let now = now[start..].to_string();
    let conn = here.db.open_conn().map_err(failed)?;
    // Edit and regenerate replace a suffix with higher IDs. A client whose
    // last message disappeared must reload instead of appending to that suffix.
    if after > 0 && number > after {
        let exists = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE dot_id=?1 AND thread_id=?2 AND id=?3 AND sender IN ('user','assistant'))",
            rusqlite::params![agent, id, after as i64], |r| r.get::<_, bool>(0),
        ).map_err(failed)?;
        if !exists {
            number = 0;
            events.clear();
            more = true;
        }
    }
    let model = "SELECT model_used FROM messages WHERE dot_id=?1 AND thread_id=?2 AND sender='assistant' ORDER BY id DESC LIMIT 1";
    let model: Option<String> = conn.query_row(model, [agent, id], |r| r.get(0)).optional().map_err(failed)?;
    // The name of an answer that no model gave.
    let model = model.filter(|name| name != "offline-router").unwrap_or_default();
    let earlier = after == 0 && all.first().is_some_and(|first| older(&conn, agent, id, first.id).unwrap_or(false));
    let mut hash = DefaultHasher::new();
    (serde_json::to_string(&(state, &waiting)).map_err(failed)?, &now, &project, plan, changes).hash(&mut hash);
    Ok(News { state, events, waiting, number, more, now, mark: format!("{:016x}", hash.finish()), model, earlier, project, plan, changes })
}

/// Whether the chat has a message before this one.
fn older(conn: &Connection, agent: &str, id: &str, before: i64) -> rusqlite::Result<bool> {
    let sql = "SELECT EXISTS(SELECT 1 FROM messages WHERE dot_id=?1 AND thread_id=?2 AND id<?3 AND sender IN ('user','assistant'))";
    conn.query_row(sql, rusqlite::params![agent, id, before], |r| r.get(0))
}

/// The messages before this number, as many of the last ones as fit into one answer.
fn earlier(here: &Here, agent: &str, id: &str, before: u64, with_project: bool) -> Result<News, No> {
    let thread = chat(here, agent, id)?;
    let project = with_project.then(|| thread.project_id.unwrap_or_default());
    let clean = |text: &str| here.db.secrets_vault.scrub_output(text);
    let all = here.db.messages_before(agent, id, FIRST, before.min(i64::MAX as u64) as i64, true).map_err(failed)?;
    let (mut events, mut length, mut first) = (Vec::new(), 0, before as i64);
    for mut message in all.into_iter().rev() {
        let of = said(&mut message, &clean);
        let long: usize = of.iter().map(|e| e.text.chars().count()).sum();
        if !events.is_empty() && (events.len() + of.len() > MAX_EVENTS || length + long > MAX_NEWS) {
            break;
        }
        (length, first) = (length + long, message.id);
        events.splice(0..0, of);
    }
    let conn = here.db.open_conn().map_err(failed)?;
    let earlier = older(&conn, agent, id, first).map_err(failed)?;
    Ok(News {
        state: State::Idle, events, waiting: Vec::new(), number: before, more: false, now: String::new(),
        mark: String::new(), model: String::new(), earlier, project, plan: false, changes: false,
    })
}

/// Why a question has no answer.
fn ending(outcome: Option<&str>) -> &'static str {
    match outcome {
        Some("stopped") => "Stopped before there was an answer.",
        Some("interrupted") => "Eva was restarted before there was an answer.",
        Some("failed") => "This message got no answer. Open the chat on that computer to see why.",
        _ => "",
    }
}

/// One saved message: what was done for it, then its text and what Eva added to it.
fn said(message: &mut ChatMessage, clean: &impl Fn(&str) -> String) -> Vec<Event> {
    let number = message.id.max(0) as u64;
    let mut all = Vec::new();
    let steps = message.tools_used.iter().filter(|_| message.sender != "user");
    all.extend(steps.map(|tool| (EventKind::Step, if tool.summary.is_empty() { tool.name.clone() } else { tool.summary.clone() })));
    let mut text = std::mem::take(&mut message.content);
    if !message.files.is_empty() {
        let names: Vec<_> = message.files.iter().map(|file| file.name.as_str()).collect();
        text = format!("{text}\n\nFiles: {}", names.join(", "));
    }
    all.push((if message.sender == "user" { EventKind::Person } else { EventKind::Answer }, text));
    all.extend(message.notices.iter().map(|notice| (EventKind::Note, notice.text.clone())));
    // The last steps are those before the answer.
    let from = all.len().saturating_sub(MAX_EVENTS);
    all.drain(..from);
    let all = all.into_iter().flat_map(|(kind, text)| news::parts(&clean(&text)).into_iter().map(move |text| Event { number, kind, text }));
    all.take(MAX_EVENTS).collect()
}

/// The steps of this chat that wait for a yes.
fn steps(db: &EvaDb, agent: &str, id: &str) -> Result<Vec<ApprovalCard>, No> {
    let (count, _) = db.pending_approval_summary().map_err(failed)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let all = db.list_approvals(LOOKED_AT).map_err(failed)?;
    let here = |card: &ApprovalCard| {
        let payload: Value = serde_json::from_str(&card.action_payload_json).unwrap_or_default();
        card.status == "pending" && card.kind == "harness_tool" && card.source_dot == agent && payload["thread_id"] == id
    };
    Ok(all.into_iter().filter(here).collect())
}

/// A step with all that its card here says. What does not fit whole can only be refused from there.
fn step(card: &ApprovalCard, clean: &impl Fn(&str) -> String) -> Waiting {
    let payload: Value = serde_json::from_str(&card.action_payload_json).unwrap_or_default();
    let of = |name: &str| payload[name].as_str().unwrap_or_default();
    let text: Vec<&str> = [card.body.trim(), of("change")].into_iter().filter(|text| !text.is_empty()).collect();
    Waiting {
        request: card.id.clone(),
        approval: true,
        title: clean(&card.title),
        text: clean(&text.join("\n")),
        reason: clean(of("why")),
        folder: clean(if of("folder").is_empty() { of("workspace") } else { of("folder") }),
        cut: false,
        options: Vec::new(),
    }
}

fn question(batch: &QuestionBatch, clean: &impl Fn(&str) -> String) -> Waiting {
    let mut card = crate::work_sessions::question_card(batch);
    card.request_id = batch.id.clone();
    news::question(&card, clean)
}

/// The choice with this name, or the words themselves. With one line for each question, each gets
/// its own.
fn answers(batch: &QuestionBatch, text: &str) -> Vec<QuestionAnswer> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    let each = lines.len() == batch.questions.len();
    let one = |(at, question): (usize, &eva_harness::QuestionItem)| {
        let said = if each { lines[at] } else { text.trim() };
        let chosen = question.options.iter().find(|option| option.label.trim() == said);
        QuestionAnswer {
            question_id: question.id.clone(),
            selected: chosen.iter().map(|option| option.id.clone()).collect(),
            custom_text: chosen.is_none().then(|| said.to_string()),
        }
    };
    batch.questions.iter().enumerate().map(one).collect()
}

/// The first answer counts. A yes counts only for a step that was shown there as a whole.
async fn reply(here: &Here, actor: &str, agent: String, id: String, request: String, answer: String) -> Result<(), No> {
    let actor = actor.to_string();
    aside(here, move |here| {
        let st = app(here)?;
        chat(here, &agent, &id)?;
        if let Some(batch) = st.questions.list_pending(Some(&agent), Some(&id)).into_iter().find(|batch| batch.id == request) {
            return st.questions.answer(&request, false, answers(&batch, &answer)).map(drop).map_err(|_| No::Gone);
        }
        let mut all = vec![steps(&here.db, &agent, &id)?.into_iter().find(|card| card.id == request).map(|card| step(&card, &str::to_string)).ok_or(No::Gone)?];
        fit_waiting(&mut all);
        let yes = match answer.as_str() {
            ALLOW if all[0].cut => return Err(No::NotShown),
            ALLOW => true,
            DENY => false,
            _ => return Err(No::Failed),
        };
        match decide(&here.cfg, &here.db, &request, yes, None, &Decider { actor, via: ACTOR.into() }, None).map_err(failed)? {
            Decided::Recorded(_) | Decided::Ran(..) => Ok(()),
            Decided::Expired(..) | Decided::Lost(..) | Decided::NotFound => Err(No::Gone),
        }
    })
    .await
}

async fn stop(here: &Here, agent: String, id: String) -> Result<(), No> {
    aside(here, move |here| {
        chat(here, &agent, &id)?;
        activity::cancel_thread(&agent, &id);
        Ok(())
    })
    .await
}

/// Where a new chat with this agent can work, and whether it can change files there from another computer.
fn places(here: &Here, agent: &str, model: Option<&str>) -> Result<ChatPlaces, No> {
    let st = app(here)?;
    let own = agent_spaces::load(&here.db, agent).map_err(failed)?;
    let dot = here.db.get_dot(agent).map_err(failed)?.filter(|dot| dot.enabled).ok_or(No::Gone)?;
    if own.as_ref().is_some_and(|p| p.archived) {
        return Err(No::Gone);
    }
    let engine = match model {
        Some(key) => crate::local::menu::peer::engine(&st.cfg, &st.db, key)?,
        None => chat_route::new_chat_engine(st, &dot.id).map_err(|()| No::NoAnswerer)?.0,
    };
    let all = projects::list_projects(&here.db).map_err(failed)?;
    let clean = |text: &str| scrub(&here.db, text);
    let mut places = Vec::new();
    for p in all.into_iter().filter(|p| p.shown && p.folder_exists) {
        let (changes, why) = match chat_route::afar_edits(&here.db, engine, &dot.id, &p.id).map_err(failed)? {
            chat_route::AfarEdits::ProjectTools | chat_route::AfarEdits::WorktreeWrite => (true, None),
            chat_route::AfarEdits::OnlyLooks => (false, Some(ChatWhy::OnlyLooks)),
            chat_route::AfarEdits::Sandbox => (false, Some(ChatWhy::Sandbox)),
            chat_route::AfarEdits::ReadOnly => (false, Some(ChatWhy::ReadOnly)),
        };
        let short = here.home.short(Path::new(&p.folder));
        let folder = if cfg!(windows) { short.replace('\\', "/") } else { short };
        places.push(ChatPlace { id: p.id, name: clean(&p.name), folder: clean(&folder), changes, why });
    }
    let saved_usual = own.map(|p| p.options.project).filter(|id| !id.trim().is_empty()).unwrap_or_default();
    let usual = if places.iter().any(|p| p.id == saved_usual) { saved_usual } else { String::new() };
    Ok(ChatPlaces { places, usual })
}

/// Only an idle, visible chat without a project can gain one from another computer.
/// Check the visible message number and folder under the same lock as the move.
fn attach(here: &Here, agent: &str, id: &str, project: &str, after: u64) -> Result<(), No> {
    let st = app(here)?;
    let mut db = here.db.open_conn().map_err(failed)?;
    let conn = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(failed)?;
    let (attached, folder, last, running): (bool, String, i64, bool) = conn.query_row(
        "SELECT t.project_id IS NOT NULL, p.folder,
                (SELECT COALESCE(MAX(id), 0) FROM messages WHERE dot_id=t.dot_id AND thread_id=t.id AND sender IN ('user','assistant')),
                EXISTS(SELECT 1 FROM messages WHERE dot_id=t.dot_id AND thread_id=t.id AND sender='user' AND turn_outcome='running')
           FROM threads t JOIN dots d ON d.id=t.dot_id JOIN projects p ON p.id=?3
           LEFT JOIN agent_settings a ON a.dot_id=t.dot_id
          WHERE t.id=?2 AND t.dot_id=?1 AND t.deleted_at IS NULL AND t.archived_at IS NULL
            AND d.enabled=1 AND COALESCE(a.archived, 0)=0 AND p.shown=1",
        [agent, id, project],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    ).optional().map_err(failed)?.ok_or(No::Gone)?;
    if attached || last <= 0 || last as u64 != after || running || activity::running_threads(agent).contains(id) {
        return Err(No::Busy);
    }
    let (_, pending) = EvaDb::pending_approval_summary_in(&conn).map_err(failed)?;
    if pending.iter().any(|t| t["dot_id"] == agent && t["thread_id"] == id)
        || !st.questions.list_pending(Some(agent), Some(id)).is_empty()
    {
        return Err(No::Busy);
    }
    let path = Path::new(&folder);
    if !path.is_dir() || !projects::is_canonical_folder(path) {
        return Err(No::NoFolder);
    }
    projects::set_thread_project_in(&conn, id, Some(project)).map_err(failed)?;
    // Drop the previous model session before a new turn can claim the new folder.
    // The conversation itself stays in the database with the same id.
    crate::chat_history::forget_sessions(&here.db.data_dir(), agent, id);
    conn.commit().map_err(failed)
}

/// Write into a chat. Without an explicit selection it keeps its last route.
async fn say(here: &Here, actor: &str, ask: Work) -> Result<Started, No> {
    let Work::ChatSay { ticket, agent, id, text, project, seen_project, seen_after, plan, model } = ask else { return Err(No::Failed) };
    let ticket = ticket.as_str();
    let st = app(here)?;
    tickets::once(here, ticket, actor, false, async {
        let (dot, is_new, by) = (agent.clone(), id.is_none(), actor.to_owned());
        let reviewed = model.as_ref().and_then(|m| m.reviewed);
        let (chat, last, pick) = aside(here, move |here| {
            let pick = model.map(|m| crate::local::menu::peer::pick(&here.cfg, &here.db, &by, &m, None)).transpose()?;
            let chat = match id {
                Some(id) => chat(here, &dot, &id)?,
                None => new(here, &dot, project.as_deref())?,
            };
            if seen_project.as_deref().is_some_and(|seen| seen != chat.project_id.as_deref().unwrap_or_default()) {
                return Err(No::Busy);
            }
            let last = here.db.last_message(&dot, &chat.id, false).map_err(failed)?;
            if let Some(after) = seen_after.or(reviewed) {
                let visible = here.db.last_message(&dot, &chat.id, true).map_err(failed)?;
                if after != visible as u64 || visible > last || reviewed.is_some_and(|n| n != after) {
                    return Err(No::Busy);
                }
            }
            Ok((chat, last, pick))
        })
        .await?;
        let mut db = here.db.clone();
        // Not at this computer, so every change and command asks.
        (db.direct_chat, db.from_afar) = (false, true);
        let sent = async {
            let chosen = chat_route::again(st, &chat, pick, reviewed.is_some()).await.map_err(|why| match why {
                chat_route::NotAgain::Old => No::OldChat,
                chat_route::NotAgain::Apps => No::Review,
                chat_route::NotAgain::Cannot => No::NoAnswerer,
            })?;
            let chosen = if plan { chosen.planning().ok_or(No::NoModel)? } else { chosen };
            let sent = crate::SentHere { dot: agent.clone(), thread: chat.id.clone(), actor: actor.into(), text, last, chosen };
            crate::take_message(st, db, sent).await.map_err(|why| match why.as_str() {
                CHAT_BUSY | CHAT_CHANGED => No::Busy,
                chat_route::REVIEW | chat_route::PLUGIN_REVIEW => No::Review,
                _ => No::Failed,
            })
        };
        if let Err(why) = sent.await {
            // A chat that was made for this message and stayed empty helps nobody.
            if is_new {
                let sql = "DELETE FROM threads WHERE id=?1 AND NOT EXISTS (SELECT 1 FROM messages WHERE thread_id=?1)";
                let _ = here.db.open_conn().map(|conn| conn.execute(sql, [&chat.id]));
            }
            return Err(why);
        }
        let started = Started { session: chat.id, number: last.max(0) as u64 };
        tickets::made(&here.db, ticket, &started)?;
        Ok(started)
    })
    .await
}

fn new(here: &Here, agent: &str, project: Option<&str>) -> Result<crate::db::ChatThread, No> {
    let own = agent_spaces::load(&here.db, agent).map_err(failed)?;
    let dot = here.db.get_dot(agent).map_err(failed)?.filter(|dot| dot.enabled).ok_or(No::Gone)?;
    if own.as_ref().is_some_and(|p| p.archived) {
        return Err(No::Gone);
    }
    let chosen = match project {
        // Absent (older asker) or explicitly "": never silently use the default project.
        None | Some("") => None,
        Some(id) => match projects::get_project(&here.db, id).map_err(failed)? {
            Some(p) if p.shown && p.folder_exists => Some(p.id),
            _ => return Err(No::Gone),
        },
    };
    here.db.create_thread_in_project(&dot.id, "New Chat", chosen.as_deref()).map_err(failed)
}

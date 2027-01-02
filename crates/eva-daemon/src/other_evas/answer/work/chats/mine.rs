//! The one list of the page: the chats of all agents and Work of this computer, with what needs
//! somebody. It is the list that another Eva gets, and what only the page here needs besides.
use super::*;
use crate::runs;
use eva_factory::FactoryStore;
use serde::Serialize;

#[cfg(test)]
mod tests;

/// How often somebody who waits hears of something new, and how often what works is looked at.
const NEWS: Duration = Duration::from_millis(400);
const WORKS: Duration = Duration::from_secs(2);
/// A run that waits for longer has its place on the page of all runs.
const WEEK: i64 = 7 * 24 * 3600;
/// Rows of the first answer, and after More.
const SHOWN: usize = 100;

#[derive(Clone, Debug, Serialize)]
pub(in crate::other_evas) struct Mine {
    mark: String,
    rows: Vec<Line>,
    /// How many older ones are not in here.
    more: usize,
    /// One for each place where somebody has to answer: the list has as many rows for them.
    asks: Vec<Ask>,
    /// There are chats in the archive.
    archived: bool,
    used: Used,
}

#[derive(Clone, Debug, Serialize)]
struct Line {
    #[serde(flatten)]
    row: Row,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_id: Option<String>,
    /// True only while a Work session actually holds a live driver (a finished terminal run
    /// reports `state = "idle"` on the wire, but is not live and can be archived or deleted).
    #[serde(skip_serializing_if = "Option::is_none")]
    live: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Where {
    Chat,
    Session,
    Run,
    /// A card that belongs to no chat, such as a draft of a message.
    Card,
}

#[derive(Clone, Debug, Serialize)]
struct Ask {
    kind: Where,
    agent: String,
    id: String,
    title: String,
    /// What is asked.
    text: String,
}

/// What somebody has or has used gets its entry in the menu.
#[derive(Clone, Copy, Debug, Default, Serialize)]
struct Used {
    routines: bool,
    agents: bool,
    build: bool,
}

/// Wait at least ten times what the last look cost, never under `NEWS`, so a slow list does not
/// peg the CPU while answers stream.
fn wait_after(took: Duration) -> Duration {
    (took * 10).max(NEWS)
}

impl Mine {
    /// The list as soon as it is another one than `seen`, or nothing after a while.
    pub(in crate::other_evas) async fn news(here: Here, seen: String, every: bool, until: Instant) -> Option<Self> {
        let mut watch = Watch::new(&here.db).ok()?;
        let asked = |here: &Here| Some((app(here).ok()?.questions.pending_threads(), refreshed(here)));
        let mut before = asked(&here)?;
        loop {
            let began = Instant::now();
            let found = aside(&here, move |here| read(here, every)).await.ok()?;
            if found.mark != seen {
                return Some(found);
            }
            let pause = wait_after(began.elapsed());
            let works = found.rows.iter().any(|line| matches!(line.row.state, State::Running | State::Starting));
            // The end of an answer is not written down: it is only over.
            let again = Instant::now() + if works { WORKS } else { Duration::from_secs(60) };
            loop {
                if Instant::now() >= until {
                    return None;
                }
                tokio::time::sleep_until(until.min(Instant::now() + pause)).await;
                let now = asked(&here)?;
                if watch.changed() || now != before || Instant::now() >= again {
                    before = now;
                    break;
                }
            }
        }
    }
}

/// When the runs were read last. That happens every few seconds somewhere else.
fn refreshed(here: &Here) -> Option<std::time::Instant> {
    app(here).ok()?.health_cache.read().ok()?.refreshed_at
}

fn read(here: &Here, every: bool) -> Result<Mine, No> {
    let st = app(here)?;
    let conn = here.db.open_conn().map_err(failed)?;
    let ChatRows { mut rows, approvals, questions } = all_rows(here, &conn, (!every).then_some(LOOKED_AT))?;
    rows.sort_by(|a, b| b.0.said.cmp(&a.0.said));
    rows.extend(before_chats(&conn, &rows)?.into_iter().map(|row| (row, None)));
    let mut asks = asks(here, &rows, approvals, &questions)?;
    asks.sort_by_key(|ask| {
        rows.iter()
            .position(|(row, _)| match ask.kind {
                Where::Chat => row.kind == RowKind::Chat && row.agent == ask.agent && row.id == ask.id,
                Where::Session => row.kind == RowKind::Session && row.id == ask.id,
                Where::Run | Where::Card => false,
            })
            .unwrap_or(usize::MAX)
    });
    // Working and waiting rows are never cut away.
    let live = |row: &Row| matches!(row.state, State::Running | State::Starting | State::NeedsYou);
    let (kept, more) = if every {
        (rows, 0)
    } else {
        let active = rows.iter().filter(|(row, _)| live(row)).count();
        let mut idle = SHOWN.saturating_sub(active);
        let (mut kept, mut more) = (Vec::with_capacity(SHOWN.max(active)), 0);
        for entry in rows {
            if live(&entry.0) {
                kept.push(entry);
            } else if idle > 0 {
                idle -= 1;
                kept.push(entry);
            } else {
                more += 1;
            }
        }
        (kept, more)
    };
    // While something works its time changes all the time, and nobody reads it.
    let still = |row: &mut Row| if matches!(row.state, State::Running | State::Starting) { row.updated.clear() };
    let rows: Vec<Line> = kept.into_iter().map(|(mut row, project_id)| {
        still(&mut row);
        scrub_row(&here.db, &mut row);
        row.title = one_line(&row.title);
        let live = (row.kind == RowKind::Session).then(|| here.sessions.get_live(&row.id).is_some());
        Line { project_id, live, row }
    }).collect();
    let archived = exists(&conn, "SELECT 1 FROM threads WHERE archived_at IS NOT NULL AND deleted_at IS NULL")?
        || here.sessions.has_archived_in(&conn).map_err(failed)?;
    let used = used(here, st, &conn)?;
    let mut mine = Mine { mark: String::new(), rows, more, asks, archived, used };
    let mut hash = DefaultHasher::new();
    serde_json::to_string(&mine).map_err(failed)?.hash(&mut hash);
    mine.mark = format!("{:016x}", hash.finish());
    Ok(mine)
}

fn exists(conn: &Connection, sql: &str) -> Result<bool, No> {
    conn.query_row(&format!("SELECT EXISTS({sql})"), [], |r| r.get(0)).map_err(failed)
}

/// What was said before Eva had more than one chat with an agent.
fn before_chats(conn: &Connection, rows: &[(Row, Option<String>)]) -> Result<Vec<Row>, No> {
    let mut found = conn
        .prepare(
            "SELECT d.id,
               (SELECT MAX(m.created_at) FROM messages m
                WHERE m.dot_id=d.id AND m.thread_id='' AND m.sender IN ('user','assistant'))
             FROM dots d WHERE d.enabled=1",
        )
        .map_err(failed)?;
    let old = found.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))).map_err(failed)?;
    let last = rows.last().map(|(row, _)| row.said.clone()).unwrap_or_default();
    let mut out = Vec::new();
    for row in old {
        let (agent, Some(at)) = row.map_err(failed)? else { continue };
        // It is the end of the list, whatever its clock said.
        let said = if last.is_empty() || at < last { at } else { last.clone() };
        out.push(Row { kind: RowKind::Chat, agent, id: String::new(), title: "Earlier messages".into(), project: String::new(), updated: said.clone(), said, state: State::Idle });
    }
    Ok(out)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The question itself, short enough for a list.
fn short(here: &Here, text: &str) -> String {
    const MOST: usize = 160;
    let text = one_line(&scrub(&here.db, text));
    if text.chars().count() <= MOST { text } else { text.chars().take(MOST - 1).chain(['…']).collect() }
}

// Keep the full run identifier and recovery commands on the approval card.
// The sidebar only has room for the project and the reason it stopped.
fn card_lines<'a>(kind: &str, title: &'a str, body: &'a str, payload: &Value) -> (String, &'a str) {
    let first = body.lines().next().unwrap_or_default();
    if kind == "wb_failure" {
        if let Some(run) = payload["wb_run_id"].as_str().filter(|s| !s.is_empty()) {
            let prefix = format!("Run failed: {run}");
            if let Some(rest) = title.strip_prefix(&prefix) {
                let reason = body.lines().nth(1).and_then(|line| line.strip_prefix("Reason: ")).unwrap_or(first);
                if rest.is_empty() {
                    return ("Run failed".into(), reason);
                }
                if let Some(repo) = rest.strip_prefix(" (").and_then(|s| s.strip_suffix(')')) {
                    return (format!("{repo} · Run failed"), reason);
                }
            }
        }
    }
    (title.into(), first)
}

fn asks(here: &Here, rows: &[(Row, Option<String>)], pending_approvals: u64, questions: &[Value]) -> Result<Vec<Ask>, No> {
    let st = app(here)?;
    let title = |agent: &str, id: &str| {
        rows.iter()
            .find(|(row, _)| row.kind == RowKind::Chat && row.agent == agent && row.id == id)
            .map(|(row, _)| one_line(&scrub(&here.db, &row.title)))
    };
    let mut asks: Vec<Ask> = Vec::new();
    let mut add = |ask: Ask| {
        // The first question of a place stands for all of them.
        if ask.kind == Where::Card || !asks.iter().any(|old| old.kind == ask.kind && old.agent == ask.agent && old.id == ask.id) {
            asks.push(ask);
        }
    };
    if pending_approvals > 0 {
        let cards = st.db.list_approvals(LOOKED_AT).map_err(failed)?;
        for card in cards.into_iter().filter(|card| card.status == "pending") {
            let payload: Value = serde_json::from_str(&card.action_payload_json).unwrap_or_default();
            let chat = payload["thread_id"].as_str().filter(|_| card.kind == "harness_tool").map(str::to_string);
            add(match chat {
                Some(id) => Ask {
                    kind: Where::Chat,
                    title: title(&card.source_dot, &id).unwrap_or_else(|| "Conversation".into()),
                    text: short(here, &card.title),
                    agent: card.source_dot,
                    id,
                },
                None => {
                    let (title, text) = card_lines(&card.kind, &card.title, &card.body, &payload);
                    Ask { kind: Where::Card, title: short(here, &title), text: short(here, text), agent: card.source_dot, id: card.id }
                }
            });
        }
    }
    for chat in questions {
        let (agent, id) = (chat["dot_id"].as_str().unwrap_or_default(), chat["thread_id"].as_str().unwrap_or_default());
        let first = st.questions.list_pending(Some(agent), Some(id)).into_iter().next();
        let text = first.and_then(|batch| batch.questions.first().map(|question| question.prompt.clone())).unwrap_or_default();
        add(Ask { kind: Where::Chat, title: title(agent, id).unwrap_or_else(|| "Conversation".into()), text: short(here, &text), agent: agent.into(), id: id.into() });
    }
    for item in here.sessions.list_needs_you() {
        let row = rows.iter().find(|(row, _)| row.kind == RowKind::Session && row.id == item.session_id);
        let said = [&item.summary, &item.title, &item.detail].into_iter().find(|text| !text.is_empty());
        add(Ask {
            kind: Where::Session,
            title: one_line(&scrub(&here.db, row.map_or(item.project_name.as_str(), |(row, _)| row.title.as_str()))),
            agent: row.map(|(row, _)| scrub(&here.db, &row.agent)).unwrap_or_default(),
            text: short(here, said.map(String::as_str).unwrap_or_default()),
            id: item.session_id,
        });
    }
    for (session_id, project_name, note) in here.sessions.repair_needs() {
        let row = rows.iter().find(|(row, _)| row.kind == RowKind::Session && row.id == session_id);
        add(Ask {
            kind: Where::Session,
            title: one_line(&scrub(&here.db, row.map_or(project_name.as_str(), |(row, _)| row.title.as_str()))),
            agent: row.map(|(row, _)| scrub(&here.db, &row.agent)).unwrap_or_default(),
            text: short(here, &note),
            id: session_id,
        });
    }
    for (run, title, status) in runs(here) {
        let text = if status == "needs_input" { "Waits for your answer" } else { "Waits for your yes" };
        if matches!(status.as_str(), "awaiting_approval" | "needs_input") {
            add(Ask { kind: Where::Run, agent: String::new(), id: run, title, text: text.into() });
        }
    }
    Ok(asks)
}

/// The runs of this computer that wait: id, title and status.
fn runs(here: &Here) -> Vec<(String, String, String)> {
    let Some(cache) = app(here).ok().and_then(|st| st.health_cache.read().ok()) else { return Vec::new() };
    let now = chrono::Utc::now().timestamp();
    let recent = |run: &&Value| run["updated_at"].as_f64().is_none_or(|at| at as i64 > now - WEEK);
    let of = |run: &Value| {
        let title = runs::title_of(run["task"].as_str().unwrap_or_default());
        Some((run["instance_id"].as_str()?.to_string(), short(here, &title), run["status"].as_str()?.to_string()))
    };
    cache.workbench["instances"].as_array().into_iter().flatten().filter(recent).filter_map(of).collect()
}

fn used(here: &Here, st: &AppState, conn: &Connection) -> Result<Used, No> {
    let routines = st.cfg.routines.custom_enabled && exists(conn, "SELECT 1 FROM custom_routines")?;
    let seeds = crate::db::FIRST_AGENTS.map(|id| format!("'{id}'")).join(",");
    let agents = exists(conn, &format!("SELECT 1 FROM dots WHERE id NOT IN ({seeds})"))?
        || exists(conn, "SELECT 1 FROM agent_settings WHERE dot_id<>'eva'")?
        || exists(conn, "SELECT 1 FROM messages WHERE dot_id<'eva'")?
        || exists(conn, "SELECT 1 FROM messages WHERE dot_id>'eva'")?;
    let build = FactoryStore::new(&here.db.data_dir()).list_names().is_ok_and(|names| !names.is_empty());
    Ok(Used { routines, agents, build })
}

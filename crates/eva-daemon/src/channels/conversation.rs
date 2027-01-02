use super::*;
use crate::{
    config::{ChatEngine, EvaConfig},
    db::DotProfile,
    projects::Project,
};
use rusqlite::OptionalExtension;

pub(super) const COMMANDS: &[(&str, &str)] = &[
    ("help", "See the shortcuts"),
    ("where", "Check the assistant and folder"),
    (
        "watch",
        "See Work and Factory counts for the selected project",
    ),
    ("agents", "List available assistants"),
    ("agent", "Start with an assistant, e.g. /agent scout"),
    ("projects", "List linked projects"),
    ("project", "Start in a project, or /project none"),
    ("new", "Start fresh with the same choices"),
    ("chats", "List chats started here"),
    ("switch", "Return to a chat, e.g. /switch 1"),
    ("status", "Check for a running reply"),
    ("stop", "Stop this chat’s reply"),
];
const CHANGED: &str =
    "That chat changed in Eva. Use /new for a fresh chat or /chats to choose another.";
const MISSING_PROJECT: &str = "Choose a linked project from /projects, or use /project none.";
const MISSING_AGENT: &str = "Choose one available assistant from /agents.";
const NO_ROUTE:&str="The selected model or account is unavailable or changed. Check Models in Eva, then start /new.";
const STOPPED: &str = "Stopped. Your next message will stay in this chat.";

pub(super) fn available(p: &Project) -> bool {
    p.shown && p.folder_exists && !p.sandbox_enabled
}
pub(super) fn enabled(cfg: &EvaConfig, dot: &DotProfile) -> bool {
    dot.enabled
        && matches!(
            cfg.chat_engine_for(&dot.id),
            ChatEngine::Harness | ChatEngine::Classic | ChatEngine::Omp | ChatEngine::Pi
        )
}

struct Chat {
    number: i64,
    thread: String,
    agent: String,
    project: String,
    selected: bool,
}
impl Chat {
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            number: r.get(0)?,
            thread: r.get(1)?,
            agent: r.get(2)?,
            project: r.get(3)?,
            selected: r.get(4)?,
        })
    }
    fn current(db: &EvaDb, id: &str) -> Result<Option<Self>> {
        db.open_conn().map_err(|_|NO_STORAGE)?.query_row(
            "SELECT number,thread,agent,project,selected FROM messaging_chats WHERE link=?1 AND selected=1",
            [id],Self::read).optional().map_err(|_|NO_STORAGE)
    }
    fn all(db: &EvaDb, id: &str, number: Option<i64>) -> Result<Vec<Self>> {
        let c = db.open_conn().map_err(|_| NO_STORAGE)?;
        let mut st = c
            .prepare(
                "SELECT number,thread,agent,project,selected FROM messaging_chats
             WHERE link=?1 AND (?2 IS NULL OR number=?2) ORDER BY number DESC LIMIT 12",
            )
            .map_err(|_| NO_STORAGE)?;
        let rows = st
            .query_map(params![id, number], Self::read)
            .map_err(|_| NO_STORAGE)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| NO_STORAGE)
    }
    fn context(&self, st: &AppState, l: &Link) -> Result<(DotProfile, Option<Project>)> {
        if l.id.starts_with("linked-")
            && (!self.project.is_empty() || self.agent != "eva" && !bots(st, l))
        {
            return Err("This chat is unavailable. Use /new for a personal chat.");
        }
        if !self.thread.is_empty() {
            let t = st
                .db
                .get_thread(&self.thread)
                .map_err(|_| NO_STORAGE)?
                .ok_or(CHANGED)?;
            if self.agent != t.dot_id || self.project != t.project_id.unwrap_or_default() {
                return Err(CHANGED);
            }
        }
        let dot = st
            .db
            .get_dot(&self.agent)
            .map_err(|_| NO_STORAGE)?
            .filter(|a| enabled(&st.cfg, a))
            .ok_or(MISSING_AGENT)?;
        let project = if self.project.is_empty() {
            None
        } else {
            if !l.project_ids.contains(&self.project) {
                return Err(MISSING_PROJECT);
            }
            Some(
                crate::projects::get_project(&st.db, &self.project)
                    .map_err(|_| NO_STORAGE)?
                    .filter(available)
                    .ok_or(MISSING_PROJECT)?,
            )
        };
        Ok((dot, project))
    }
    fn describe(&self, st: &AppState, l: &Link) -> Result<String> {
        let (dot, project) = self.context(st, l)?;
        let name = project.map_or_else(|| "No project".to_string(), |p| p.name);
        let tag = if self.number == 0 {
            "New chat".into()
        } else {
            format!("#{}", self.number)
        };
        Ok(format!("{tag} · {} · {name}", dot.name))
    }
    fn activate(&mut self, st: &AppState, l: &Link) -> Result<()> {
        self.context(st, l)?;
        if self.thread.is_empty() {
            let project = (!self.project.is_empty()).then_some(self.project.as_str());
            self.thread = st
                .db
                .create_thread_in_project(
                    &self.agent,
                    &format!("{} · {}", l.kind.title(), l.label),
                    project,
                )
                .map_err(|_| NO_STORAGE)?
                .id;
        }
        let mut c = st.db.open_conn().map_err(|_| NO_STORAGE)?;
        let tx = c
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| NO_STORAGE)?;
        tx.execute(
            "UPDATE messaging_chats SET selected=0 WHERE link=?1 AND selected=1",
            [&l.id],
        )
        .map_err(|_| NO_STORAGE)?;
        if self.number == 0 {
            self.number = tx
                .query_row(
                    "SELECT COALESCE(MAX(number),0)+1 FROM messaging_chats WHERE link=?1",
                    [&l.id],
                    |r| r.get(0),
                )
                .map_err(|_| NO_STORAGE)?;
            tx.execute("INSERT INTO messaging_chats(link, number, thread, agent, project, selected) VALUES(?1,?2,?3,?4,?5,1)",
                params![l.id,self.number,self.thread,self.agent,self.project]).map_err(|_|NO_STORAGE)?;
        } else if tx
            .execute(
                "UPDATE messaging_chats SET selected=1 WHERE link=?1 AND number=?2 AND thread=?3",
                params![l.id, self.number, self.thread],
            )
            .map_err(|_| NO_STORAGE)?
            != 1
        {
            return Err(CHANGED);
        }
        tx.commit().map_err(|_| NO_STORAGE)?;
        self.selected = true;
        Ok(())
    }
    fn reset(&mut self) {
        self.thread.clear();
        self.number = 0;
        self.selected = false;
    }
}

fn projects(db: &EvaDb, link: &Link) -> Result<Vec<Project>> {
    Ok(crate::projects::list_projects(db)
        .map_err(|_| NO_STORAGE)?
        .into_iter()
        .filter(|p| link.project_ids.contains(&p.id) && available(p))
        .collect())
}
fn bots(st: &AppState, l: &Link) -> bool {
    if !l.id.starts_with("linked-") {
        return true;
    }
    #[cfg(unix)]
    {
        st.db.whatsapp.can_choose_bots(l)
    }
    #[cfg(not(unix))]
    {
        let _ = st;
        false
    }
}
fn agents(st: &AppState, link: &Link) -> Result<Vec<DotProfile>> {
    Ok(st
        .db
        .list_dots()
        .map_err(|_| NO_STORAGE)?
        .into_iter()
        .filter(|a| enabled(&st.cfg, a) && (a.id == "eva" || bots(st, link)))
        .collect())
}
fn parse<'a>(input: &'a str, link: &Link) -> (&'a str, &'a str) {
    if !input.starts_with('/') {
        return ("", input);
    }
    let mut parts = input.splitn(2, char::is_whitespace);
    let verb = parts.next().unwrap_or("");
    let verb = if let Some((cmd, to)) = verb.split_once('@') {
        if link.kind != Kind::Telegram || !to.eq_ignore_ascii_case(&link.bot_name) {
            return ("?", input);
        }
        cmd
    } else {
        verb
    };
    (verb, parts.next().unwrap_or_default().trim())
}
fn exact<'a, T>(all: impl Iterator<Item = &'a T>, why: &'static str) -> Result<&'a T> {
    let mut iter = all;
    let v = iter.next().ok_or(why)?;
    if iter.next().is_some() {
        return Err(why);
    }
    Ok(v)
}

enum Action {
    Answer(String),
    Progress(Project),
    Ask(Chat),
}
fn command(st: &AppState, link: &Link, text: &str, busy: bool) -> Result<Action> {
    let (cmd, arg) = parse(text, link);
    if link.id.starts_with("linked-")
        && matches!(
            cmd,
            "/project" | "/projects" | "/workspaces" | "/workspace" | "/watch"
        )
    {
        return Err("Your personal chats have no workspace access.".into());
    }
    if link.id.starts_with("linked-") && matches!(cmd, "/start" | "/help") {
        let more = if bots(st, link) {
            " Use /agents to choose an assistant."
        } else {
            ""
        };
        return Ok(Action::Answer(format!("Ask me a question or send a photo with an optional caption. I can reply here with a chart, picture or PDF. /remember followed by a note saves it for this number. Use /memory to review or /forget 1 to remove a note.\n/new, /chats, /switch 1, /where, /stop.{more}\nPhotos and chat messages go to the model. The dashboard owner can see conversations. Use /pdfs if sending is enabled.")));
    }
    let answer = |text: String| Ok(Action::Answer(text));
    let mut chat = Chat::current(&st.db, &link.id)?.unwrap_or_else(|| Chat {
        number: 0,
        thread: String::new(),
        agent: "eva".into(),
        project: String::new(),
        selected: false,
    });
    let args_allowed = matches!(cmd, "" | "/agent" | "/project" | "/workspace" | "/switch");
    if !arg.is_empty() && !args_allowed {
        return Err("Use /help to check the command. No message was sent to a model.");
    }
    match cmd {
        "/start" | "/help" => {
            return answer(format!(
                "Private chat · Plan mode\n{}\n\n{} No remote approvals.",
                COMMANDS
                    .iter()
                    .map(|(key, desc)| {
                        let prefix = if link.existing
                            && matches!(*key, "help" | "stop" | "status" | "watch")
                        {
                            "/chat "
                        } else {
                            ""
                        };
                        format!("{prefix}/{key}  {desc}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                if link.existing {
                    "Ask with /chat followed by a question. Ordinary messages go to the original assistant."
                } else {
                    "Send text to ask."
                }
            ))
        }
        "/watch" => {
            if !link.show_progress {
                return Err("Progress is off. Choose Settings → Messaging → Edit projects in Eva to enable counts.");
            }
            let (_, project) = chat.context(st, link)?;
            return Ok(Action::Progress(project.ok_or(MISSING_PROJECT)?));
        }
        "/where" | "/status" => {
            return answer(format!(
                "{}\n{} · {}",
                chat.describe(st, link)?,
                if link.id.starts_with("linked-") {
                    "WhatsApp"
                } else {
                    "Plan"
                },
                if busy {
                    if link.existing {
                        "Answering. /chat /stop to interrupt."
                    } else {
                        "Answering. /stop to interrupt."
                    }
                } else {
                    "Ready."
                }
            ))
        }
        "/agents" => {
            return answer(format!(
                "Choose an assistant\n{}",
                agents(st, link)?
                    .iter()
                    .map(|a| format!("/agent {}  ·  {}", a.id, a.name))
                    .collect::<Vec<_>>()
                    .join("\n")
            ))
        }
        "/projects" | "/workspaces" => {
            let names = projects(&st.db, link)?
                .into_iter()
                .map(|p| format!("/project {}", p.name))
                .collect::<Vec<_>>();
            if names.is_empty() {
                return answer(
                    "No linked projects. Choose folders in Settings → Messaging.".into(),
                );
            }
            return answer(format!(
                "Linked projects\n{}\n/project none",
                names.join("\n")
            ));
        }
        "/chats" => {
            let list = Chat::all(&st.db, &link.id, None)?;
            if list.is_empty() {
                return answer(
                    if link.existing {
                        "No chats here yet. Use /chat with a question or /new."
                    } else {
                        "No chats here yet. Send text or use /new."
                    }
                    .into(),
                );
            }
            return answer(
                list.iter()
                    .map(|c| {
                        let info = c
                            .describe(st, link)
                            .unwrap_or_else(|_| format!("#{} · Unavailable", c.number));
                        let flag = if c.selected { " · current" } else { "" };
                        format!("{info}{flag}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
                    + "\n/switch 1 to return to chat #1",
            );
        }
        _ if busy => return Err("I’m still answering here. Use /stop or wait for the reply."),
        "/new" => {
            if chat.context(st, link).is_err() {
                chat.project.clear();
                chat.agent = "eva".into();
            }
            chat.reset();
        }
        "/switch" => {
            let why = "Choose a chat number from /chats.";
            let n = arg
                .trim_start_matches('#')
                .parse::<i64>()
                .map_err(|_| why)?;
            chat = Chat::all(&st.db, &link.id, Some(n))?.pop().ok_or(why)?;
        }
        "/agent" => {
            let list = agents(st, link)?;
            let dot = exact(
                list.iter()
                    .filter(|a| a.id.eq_ignore_ascii_case(arg) || a.name.eq_ignore_ascii_case(arg)),
                MISSING_AGENT,
            )?;
            chat.reset();
            chat.agent.clone_from(&dot.id);
        }
        "/project" | "/workspace" => {
            chat.reset();
            if arg.eq_ignore_ascii_case("none") {
                chat.project.clear();
            } else {
                let list = projects(&st.db, link)?;
                let p = exact(
                    list.iter()
                        .filter(|p| p.name.to_lowercase() == arg.to_lowercase()),
                    MISSING_PROJECT,
                )?;
                chat.project.clone_from(&p.id);
            }
        }
        "" => {
            if chat.number == 0 {
                chat.activate(st, link)?;
            }
            chat.context(st, link)?;
            return Ok(Action::Ask(chat));
        }
        _ => return Err("Unknown command. Use /help. No model was called."),
    }
    chat.activate(st, link)?;
    answer(format!(
        "{}\nReady. {}",
        chat.describe(st, link)?,
        if link.existing {
            "Ask with /chat followed by a question."
        } else {
            "Send your question."
        }
    ))
}

// No model request or message history. Never enumerate agents or other projects.
fn progress(hub: &Hub, project: &Project) -> Result<String> {
    let folder =
        crate::projects::canonicalize_clean(&project.folder).map_err(|_| MISSING_PROJECT)?;
    if folder != std::path::Path::new(&project.folder) {
        return Err(MISSING_PROJECT);
    }
    let db = hub.st.db.open_conn().map_err(|_| NO_STORAGE)?;
    let (running, waiting, ready) = db
        .query_row(
            "SELECT count(*) FILTER(WHERE status IN ('starting','running')),
                count(*) FILTER(WHERE status='needs_you'), count(*) FILTER(WHERE status='idle')
         FROM work_sessions WHERE project_id=?1 AND ended_at IS NULL",
            [&project.id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .map_err(|_| NO_STORAGE)?;
    let factory = hub.batches.project_progress(&folder);
    Ok(format!(
        "Work · {running} running · {waiting} waiting · {ready} ready\nFactory · {factory}"
    ))
}

pub(super) fn dispatch(
    hub: &Hub,
    session: &Arc<Session>,
    link: &Link,
    text: &str,
    photo: Option<Photo>,
) -> Option<String> {
    if parse(text, link) == ("/stop", "") {
        return Some(
            if session.stop() {
                "Stopping this reply. An in-flight call may finish first."
            } else {
                "Nothing is running here."
            }
            .into(),
        );
    }
    let busy = {
        // Closing a session waits for an already-started note update before
        // retiring that number's notes. A late command cannot recreate them.
        let live = session.lock();
        if session.closed() {
            return None;
        }
        if let Some(note) = phone_notes::command(&hub.st.db, link, text) {
            return Some(note.unwrap_or_else(String::from));
        }
        live.active.is_some()
    };
    let chat = match command(&hub.st, link, text, busy) {
        Ok(Action::Answer(output)) => return Some(output),
        Ok(Action::Progress(project)) => {
            return Some(progress(hub, &project).unwrap_or_else(String::from))
        }
        Err(e) if link.existing => {
            return Some(
                e.replace("/help", "/chat /help")
                    .replace("/stop", "/chat /stop"),
            )
        }
        Err(e) => return Some(e.into()),
        Ok(Action::Ask(c)) => c,
    };
    let cancel = eva_harness::Cancel::new();
    {
        let mut live = session.lock();
        if session.closed() || !live.link.enabled() || live.link.id != link.id {
            return None;
        }
        live.active = Some(cancel.clone());
    }
    let session = session.clone();
    let hub = hub.clone();
    let link = link.clone();
    let question = text.to_string();
    let phone = (link.kind == Kind::Whatsapp && link.id.starts_with("linked-")).then(|| {
        let clients = hub.clients.clone();
        let target = link.clone();
        PhoneTurn::new(photo, &link.id, move || clients.authorized(&target))
    });
    tokio::spawn(async move {
        let out = ask(&hub.st, &chat, &link, question, cancel.clone(), phone).await;
        if !session.closed() {
            if cancel.is_stopped() {
                transport::reply(hub, session.clone(), link, STOPPED.into()).await;
            } else {
                let (answer, attachment) = out.unwrap_or_else(|e| (e.into(), None));
                transport::answer(hub, session.clone(), link, answer, attachment, Some(cancel)).await;
            }
        }
        session.lock().active = None;
    });
    None
}

/// Only advance through messages recorded by this exact phone turn. A desktop
/// follow-up can have the same provider, model and plugin scope. It must still
/// never be included in the next message from a paired device.
fn advance_phone_position(db: &EvaDb, thread: &str, turn: &str, previous: i64) -> Result<()> {
    let count = db
        .open_conn()
        .map_err(|_| NO_STORAGE)?
        .execute(
            "UPDATE messaging_chats SET last_phone_message=
           (SELECT MAX(id) FROM messages WHERE thread_id=?1 AND turn_id=?2)
         WHERE thread=?1 AND selected=1 AND last_phone_message=?3
          AND EXISTS (SELECT 1 FROM messages WHERE thread_id=?1 AND id>?3
                      AND turn_id=?2 AND sender='user' AND turn_outcome<>'running')
          AND NOT EXISTS (SELECT 1 FROM messages WHERE thread_id=?1 AND id>?3
                          AND turn_id IS NOT ?2)",
            params![thread, turn, previous],
        )
        .map_err(|_| NO_STORAGE)?;
    if count != 1 {
        return Err(CHANGED);
    }
    Ok(())
}

async fn ask(
    st: &AppState,
    chat: &Chat,
    link: &Link,
    input: String,
    cancel: eva_harness::Cancel,
    phone: Option<PhoneTurn>,
) -> Result<(String, Option<visual::Attachment>)> {
    let (dot, _) = chat.context(st, link)?;
    let engine = match st.cfg.chat_engine_for(&dot.id) {
        ChatEngine::Classic => ChatEngine::Harness,
        engine => engine,
    };
    let latest: i64 = st
        .db
        .open_conn()
        .map_err(|_| NO_STORAGE)?
        .query_row(
            // claim_turn compares this position to the latest message and
            // checks the selected project together under its write lock.
            "SELECT last_phone_message FROM messaging_chats
             WHERE agent=?1 AND thread=?2 AND link=?3 AND selected=1",
            params![dot.id, chat.thread, link.id],
            |r| r.get(0),
        )
        .map_err(|_| NO_STORAGE)?;
    let mut route = crate::chat_route::channel(st, engine, &chat.project)
        .await
        .map_err(|_| NO_ROUTE)?;
    let picture = phone.as_ref().is_some_and(|turn| turn.photo.is_some());
    route.phone = phone.clone();
    let cfg = st.cfg.clone();
    let db = st.db.clone();
    let thread = chat.thread.clone();
    let actor = format!("messaging:{}", link.id);
    let out = tokio::task::spawn_blocking(move || {
        if cancel.is_stopped() {
            return Err(STOPPED);
        }
        let rec = crate::activity::TurnRecorder::start_with_stop(
            &db,
            &dot.id,
            &thread,
            Box::new(|_| {}),
            cancel,
        );
        let result = crate::activity::run_turn_recorded_with_options(
            &cfg,
            &db,
            &dot.id,
            &thread,
            &actor,
            &input,
            &crate::router::no_progress,
            &crate::harness_chat::no_delta,
            &rec,
            crate::agent::TurnRunOptions {
                latest_message_id: Some(latest),
                route: Some(route),
                chat_engine: Some(engine),
                chat_mode: Some("plan".into()),
                ..Default::default()
            },
        );
        let position = advance_phone_position(&db, &thread, rec.id(), latest);
        let (m, _) = result.map_err(|e| {
            if e == crate::db::CHAT_CHANGED || e == crate::db::CHAT_BUSY {
                CHANGED
            } else if picture {
                "This model could not analyze your photo. Try a smaller picture or ask the owner to check the selected vision model."
            } else if e == "No model answered." || e == "No answer was produced." {
                "I couldn’t finish that reply. Please try again here in a moment."
            } else {
                NO_ROUTE
            }
        })?;
        position?;
        if m.turn_outcome.as_deref() != Some("done") || m.content.trim().is_empty() {
            return Err("No answer was produced. Check the chat in Eva before trying again.");
        }
        Ok((m.content, phone.and_then(|turn| turn.take(m.id))))
    })
    .await
    .map_err(|_| NO_ROUTE)??;
    chat.context(st, link)?;
    Ok(out)
}

#[cfg(test)]
pub(super) mod tests;

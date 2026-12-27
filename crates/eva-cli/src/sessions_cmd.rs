//! `eva sessions` lists chats, Work sessions and chats of this command. `eva resume` opens one.

use crate::base::joined;
#[cfg(feature = "full")]
use crate::chat::api::ChatApi;
#[cfg(feature = "full")]
use crate::chat::talk::Recent;
#[cfg(feature = "full")]
use crate::chat::{self, at_terminal, daemon, open_terminal, since, since_text, ChatArgs};
#[cfg(not(feature = "full"))]
use crate::chat::{self, at_terminal, open_terminal, since, ChatArgs};
use crate::front::resume_list::{self, Conversations};
use crate::harness_cmd::{decode_session_model, sessions_dir};
#[cfg(feature = "full")]
use crate::home::data::{Overview, Work};
#[cfg(feature = "full")]
use crate::{emit_error, eva_data_dir, out_line, print_json, work_cmd, Style};
#[cfg(not(feature = "full"))]
use crate::{emit_error, eva_data_dir, out_line, print_json, Style};
#[cfg(feature = "full")]
use chrono::DateTime;
use clap::Subcommand;
use eva_agent::chats;
use eva_harness::{Session, SessionInfo};
#[cfg(test)]
use eva_tui::{clip, pad, width};
use eva_tui::{Item, Keys, Paint, Picker, TerminalKeys};
use serde::Serialize;
use std::io;
use std::path::Path;
use std::process::ExitCode;

/// Rows on a terminal. A pipe gets all of them.
#[allow(dead_code)]
const SHOWN: usize = 25;
#[cfg(feature = "full")]
/// The most chats of one agent that Eva lists.
const CHATS: usize = 1000;

#[derive(Subcommand)]
pub(crate) enum SessionsAction {
    /// List your sessions, the newest first.
    List,
}

#[derive(Serialize)]
struct Output {
    sessions_dir: String,
    /// Chats in a folder, which `eva chat --local` and `eva run` keep in files.
    sessions: Vec<SessionListItem>,
    #[cfg(feature = "full")]
    /// Whether Eva answered. Without it `chats` and `work` are empty.
    eva_running: bool,
    #[cfg(feature = "full")]
    chats: Vec<ChatItem>,
    #[cfg(feature = "full")]
    work: Vec<WorkItem>,
}

#[cfg(feature = "full")]
#[derive(Serialize)]
struct ChatItem {
    id: String,
    title: String,
    agent: String,
    project_id: String,
    updated_at: String,
}

#[cfg(feature = "full")]
#[derive(Serialize)]
struct WorkItem {
    id: String,
    title: String,
    project: String,
    state: String,
    updated_at: String,
}

#[derive(Serialize)]
struct SessionListItem {
    id: String,
    workspace: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    messages: usize,
    started_ms: Option<u64>,
    last_used_ms: u64,
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    carried_from: Option<String>,
}

impl SessionListItem {
    fn from_info(info: SessionInfo, carried_from: Option<String>) -> Self {
        let (provider, model) = match info.model.as_deref().map(str::trim).filter(|s| !s.is_empty() && *s != chats::NO_MODEL) {
            Some(raw) => {
                let (p, m) = decode_session_model(raw);
                (Some(p.as_str().to_string()), Some(m.to_string()))
            }
            None => (None, None),
        };
        Self {
            id: info.id,
            workspace: info.workspace,
            provider,
            model,
            messages: info.message_count,
            started_ms: info.started_ms,
            last_used_ms: info.last_used_ms,
            title: info.title,
            carried_from,
        }
    }
}

fn detect_carried_from(dir: &Path, id: &str) -> Option<String> {
    if !id.starts_with("carry-") {
        return None;
    }
    let session = Session::load(dir, id).ok()?;
    for msg in session.messages() {
        if let eva_harness::Message::System { content } = msg {
            if let Some(rest) = content.strip_prefix("Carried over from ") {
                let tool = rest.split(" (id: ").next()?.trim();
                if !tool.is_empty() {
                    return Some(tool.to_string());
                }
            }
        }
    }
    None
}


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    #[cfg(feature = "full")]
    Chat,
    #[cfg(feature = "full")]
    Work,
    /// Kept in a file of this command, not by the running Eva.
    Local,
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    kind: Kind,
    id: String,
    title: String,
    detail: String,
    /// Seconds since 1970, to put the newest first.
    used: i64,
}

#[cfg(feature = "full")]
fn seconds(time: &str) -> i64 {
    DateTime::parse_from_rfc3339(time.trim()).map_or(0, |t| t.timestamp())
}

impl Entry {
    #[cfg(feature = "full")]
    fn chat(c: &Recent, project: &str) -> Self {
        let detail = joined(&["chat", &c.agent_name, project, &since_text(&c.updated)]);
        Self { kind: Kind::Chat, id: c.id.clone(), title: c.title.clone(), detail, used: seconds(&c.updated) }
    }

    #[cfg(feature = "full")]
    fn work(w: &Work) -> Self {
        let detail = format!("Work · {}", w.detail());
        Self { kind: Kind::Work, id: w.id.clone(), title: w.title.clone(), detail, used: seconds(&w.updated) }
    }

    fn local(s: &SessionListItem) -> Self {
        let used = s.last_used_ms / 1000;
        let from = s.carried_from.as_deref().map(|tool| format!("[from {tool}]")).unwrap_or_default();
        let folder = s.workspace.as_deref().map(|w| chat::short_folder(Path::new(w))).unwrap_or_default();
        let model = s.model.as_deref().unwrap_or_default();
        Self {
            kind: Kind::Local,
            id: s.id.clone(),
            title: s.title.clone().unwrap_or_else(|| "Chat without a message".into()),
            detail: joined(&["terminal chat", model, &folder, &since(used), &from]),
            used: i64::try_from(used).unwrap_or(0),
        }
    }
}

#[cfg(feature = "full")]
fn incomplete_list(why: &str) -> String {
    format!("{why} Chats with agents and Work sessions are not in this list.")
}

#[cfg(feature = "full")]
fn session_notice(error: crate::daemon_client::DaemonError, terminal: bool) -> String {
    if terminal && matches!(error, crate::daemon_client::DaemonError::NotRunning(_)) {
        "Showing local chats only. Start Eva to see agent chats and Work sessions.".into()
    } else {
        incomplete_list(&error.user_message())
    }
}

#[cfg(feature = "full")]
/// Everything there is to go on with, and whether Eva answered.
fn load() -> Result<(Vec<SessionListItem>, Result<Overview, String>), String> {
    let dir = sessions_dir();
    let kept = chats::full_list(&eva_data_dir())?;
    let eva = match daemon::connect() {
        Ok(api) => of_eva(api.as_ref()).map_err(|why| incomplete_list(&why)),
        Err(error) => Err(session_notice(error, at_terminal())),
    };
    let (kept, eva) = once(kept, eva);
    let kept = kept.into_iter().map(|info| {
        let from = detect_carried_from(&dir, &info.id);
        SessionListItem::from_info(info, from)
    });
    Ok((kept.collect(), eva))
}

#[cfg(not(feature = "full"))]
/// Earlier chats kept in files on this computer.
fn load_local() -> Result<Vec<SessionListItem>, String> {
    let dir = sessions_dir();
    let mut kept = chats::full_list(&eva_data_dir())?;
    kept.retain(|info| info.model.as_deref() != Some(chats::NO_MODEL));
    let kept = kept.into_iter().map(|info| {
        let from = detect_carried_from(&dir, &info.id);
        SessionListItem::from_info(info, from)
    });
    Ok(kept.collect())
}

#[cfg(feature = "full")]
/// Each conversation once. The running Eva shows the chats of a terminal too, but they go on
/// here. The files of her own sessions name no model.
fn once(mut kept: Vec<SessionInfo>, mut eva: Result<Overview, String>) -> (Vec<SessionInfo>, Result<Overview, String>) {
    kept.retain(|info| info.model.as_deref() != Some(chats::NO_MODEL));
    if let Ok(eva) = &mut eva {
        for info in &mut kept {
            if let Some(work) = eva.work.iter().find(|work| work.id == info.id) {
                let has_name = eva_data_dir().join("work-native").join(format!("{}.name", info.id)).exists();
                if !has_name && !work.title.is_empty() && work.title != "Work session" {
                    info.title = Some(work.title.clone());
                }
            }
        }
        eva.work.retain(|work| !kept.iter().any(|info| info.id == work.id));
    }
    (kept, eva)
}

#[cfg(feature = "full")]
fn of_eva(api: &dyn ChatApi) -> Result<Overview, String> {
    Overview::load(api, CHATS).map_err(|e| e.message)
}

#[cfg(feature = "full")]
fn entries(kept: &[SessionListItem], eva: &Overview) -> Vec<Entry> {
    let project = |id: &str| eva.projects.iter().find(|p| p.id == id).map_or("", |p| &p.name);
    let mut list: Vec<Entry> = eva.chats.iter().map(|c| Entry::chat(c, project(&c.project))).collect();
    list.extend(eva.work.iter().map(Entry::work));
    list.extend(kept.iter().map(Entry::local));
    list.sort_by_key(|e| std::cmp::Reverse(e.used));
    list
}

#[cfg(not(feature = "full"))]
fn entries_local(kept: &[SessionListItem]) -> Vec<Entry> {
    let mut list: Vec<Entry> = kept.iter().map(Entry::local).collect();
    list.sort_by_key(|e| std::cmp::Reverse(e.used));
    list
}

#[cfg(feature = "full")]
fn active_work_ids_from_value(body: &serde_json::Value) -> std::collections::HashSet<String> {
    let mut ids = std::collections::HashSet::new();
    for s in body["sessions"].as_array().into_iter().flatten() {
        let Some(id) = s["id"].as_str() else { continue };
        let status = s["status"].as_str().unwrap_or("");
        let live = s["live"] == true;
        let open_in_terminal = s["open_in_terminal"] == true;
        let running = matches!(status, "running" | "starting");
        let waiting = status == "needs_you"
            || s["pending_approvals_count"].as_u64().unwrap_or(0) > 0
            || s["pending_questions_count"].as_u64().unwrap_or(0) > 0;
        if live || open_in_terminal || running || waiting {
            ids.insert(id.to_string());
        }
    }
    for item in body["needs_you"].as_array().into_iter().flatten() {
        if let Some(id) = item["session_id"].as_str() {
            ids.insert(id.to_string());
        }
    }
    ids
}

#[cfg(feature = "full")]
fn active_work_ids_for_clean() -> Result<std::collections::HashSet<String>, String> {
    let api = match work_cmd::connect_work_api() {
        Ok(api) => api,
        Err(crate::daemon_client::DaemonError::NotRunning(_)) => {
            return Ok(std::collections::HashSet::new());
        }
        Err(e) => {
            return Err(format!(
                "Could not check running conversations in Eva: {}",
                e.user_message()
            ));
        }
    };
    let body = api
        .get_json("/api/local/work-sessions?activity=true")
        .map_err(|e| format!("Could not check running conversations in Eva: {}", e.user_message()))?;
    Ok(active_work_ids_from_value(&body))
}

pub(crate) fn run_sessions(clean: bool, older_than: Option<&str>, show_all: bool, json: bool, style: &Style) -> io::Result<ExitCode> {
    let data = eva_data_dir();
    if clean {
        if json {
            return emit_error(
                "eva sessions --clean asks for confirmation on a terminal and does not support --json.",
                true,
                2,
            );
        }
        let interactive = at_terminal();
        let now = crate::front::resume_list::now_secs();
        let mut stdin = io::stdin().lock();
        let mut stdout = io::stdout().lock();
        #[cfg(feature = "full")]
        let result = crate::front::resume_list::run_clean_with(
            &data,
            older_than,
            now,
            active_work_ids_for_clean,
            interactive,
            &mut stdin,
            &mut stdout,
        );
        #[cfg(not(feature = "full"))]
        let result = crate::front::resume_list::run_clean_with(
            &data,
            older_than,
            now,
            || Ok(std::collections::HashSet::new()),
            interactive,
            &mut stdin,
            &mut stdout,
        );
        return match result {
            Ok(_) => Ok(ExitCode::SUCCESS),
            Err(why) => emit_error(&why, false, 2),
        };
    }

    #[cfg(feature = "full")]
    let (kept, eva) = match load() {
        Ok(found) => found,
        Err(why) => return emit_error(&why, json, 1),
    };
    #[cfg(not(feature = "full"))]
    let kept = match load_local() {
        Ok(found) => found,
        Err(why) => return emit_error(&why, json, 1),
    };
    #[cfg(feature = "full")]
    let missing = eva.as_ref().err().cloned();
    #[cfg(feature = "full")]
    let eva = eva.unwrap_or_default();
    if json {
        #[cfg(feature = "full")]
        return print_json(&Output {
            sessions_dir: sessions_dir().to_string_lossy().into_owned(),
            sessions: kept,
            eva_running: missing.is_none(),
            chats: eva
                .chats
                .into_iter()
                .map(|c| ChatItem { id: c.id, title: c.title, agent: c.agent, project_id: c.project, updated_at: c.updated })
                .collect(),
            work: eva
                .work
                .into_iter()
                .map(|w| WorkItem { id: w.id, title: w.title, project: w.project_name, state: w.state, updated_at: w.updated })
                .collect(),
        });
        #[cfg(not(feature = "full"))]
        return print_json(&Output {
            sessions_dir: sessions_dir().to_string_lossy().into_owned(),
            sessions: kept,
        });
    }
    let folder = std::env::current_dir().unwrap_or_default();
    let signs = eva_tui::Signs::known(|k| std::env::var(k).ok());
    if at_terminal() {
        for banner in crate::front::going_on::load_banners(&data, &folder) {
            out_line(&banner.text(style, signs))?;
        }
        #[cfg(feature = "full")]
        let unified = crate::front::chats::merge(chats::all(&data), Some(&eva));
        #[cfg(not(feature = "full"))]
        let unified = crate::front::chats::merge(chats::all(&data));
        if unified.is_empty() {
            out_line("No saved sessions.")?;
        } else {
            let columns = TerminalKeys.size().0;
            let lanes = crate::front::models::lanes(&data);
            let put_away_after = crate::settings_cmd::put_away_after_in(&data);
            let unseen = crate::front::going_on::unseen_finished_ids(&data);
            let now = crate::front::resume_list::now_secs();
            for row in crate::front::resume_list::format_sessions_table(
                &unified,
                &folder,
                &lanes,
                put_away_after,
                now,
                &unseen,
                show_all,
                columns,
                style,
                signs,
            ) {
                out_line(&row)?;
            }
        }
    } else {
        #[cfg(feature = "full")]
        let list = entries(&kept, &eva);
        #[cfg(not(feature = "full"))]
        let list = entries_local(&kept);
        if list.is_empty() {
            out_line("No saved sessions.")?;
        } else {
            for e in &list {
                out_line(&format!("{}  {}  {}", e.id, eva_tui::clean(&e.title).replace('\n', " "), e.detail))?;
            }
        }
    }
    #[cfg(feature = "full")]
    if let Some(missing) = missing {
        eprintln!("{missing}");
    }
    Ok(ExitCode::SUCCESS)
}

/// One line for each entry where it fits, else two. The first eight signs name a chat.
#[cfg(test)]
fn table(list: &[Entry], columns: usize, style: &Style) -> Vec<String> {
    #[cfg(feature = "full")]
    let id = |e: &Entry| if e.kind == Kind::Chat { e.id.chars().take(8).collect() } else { e.id.clone() };
    #[cfg(not(feature = "full"))]
    let id = |e: &Entry| e.id.clone();
    let widest = |of: &dyn Fn(&Entry) -> usize| list.iter().map(of).max().unwrap_or(0);
    let ids = widest(&|e| width(&id(e)));
    let titles = widest(&|e| width(&e.title)).min(columns * 2 / 5);
    let details = columns.saturating_sub(ids + titles + 5);
    if details < 30 {
        return list
            .iter()
            .flat_map(|e| [clip(&e.title, columns - 1), style.dim(&clip(&format!("  {} · {}", id(e), e.detail), columns - 1))])
            .collect();
    }
    list.iter()
        .map(|e| format!("{}  {}  {}", pad(&id(e), ids), pad(&e.title, titles), style.dim(&clip(&e.detail, details))))
        .collect()
}

/// `eva resume`: choose from the list, or name an ID, short ID, or words of its name.
pub(crate) fn run_resume(query: Option<&str>, json: bool, style: &Style) -> io::Result<ExitCode> {
    if json || !at_terminal() {
        let msg = "eva resume opens a chat on a terminal. eva sessions --json lists what there is.";
        return emit_error(msg, json, 2);
    }
    let data = eva_data_dir();
    let here = std::env::current_dir().unwrap_or_default();
    let signs = eva_tui::Signs::known(|k| std::env::var(k).ok());
    for banner in crate::front::going_on::load_banners(&data, &here) {
        out_line(&banner.text(style, signs))?;
    }

    #[cfg(feature = "full")]
    let all = crate::front::chats::load_all(&data, None);
    #[cfg(not(feature = "full"))]
    let all = crate::front::chats::merge(chats::all(&data));

    let chosen = match query.map(str::trim).filter(|s| !s.is_empty()) {
        Some(q) => match chats::resolve(&all, crate::front::chats::Entry::id, crate::front::chats::Entry::title, q) {
            chats::Match::One(i) => Some(all[i].clone()),
            chats::Match::Many(hits) => {
                let narrowed: Vec<_> = hits.into_iter().map(|i| all[i].clone()).collect();
                let (_raw, mut screen, _) = open_terminal(false)?;
                let picked = resume_list::choose(&mut screen, &data, &here, "", Conversations::Matches(narrowed))?.entry;
                screen.close()?;
                picked
            }
            chats::Match::None => {
                #[cfg(feature = "full")]
                if is_work(q) {
                    crate::front::going_on::mark_looked_at(&data, q);
                    return match work_cmd::connect_work_api() {
                        Ok(api) => work_cmd::attach_here(api, q),
                        Err(why) => emit_error(&why.user_message(), false, 1),
                    };
                }
                let (_raw, mut screen, _) = open_terminal(false)?;
                screen.say(&format!("No conversation matches \"{q}\"."), Paint::dim)?;
                let picked = resume_list::choose(&mut screen, &data, &here, "", Conversations::All(all))?.entry;
                screen.close()?;
                picked
            }
        },
        None => {
            let (_raw, mut screen, _) = open_terminal(false)?;
            let picked = resume_list::choose(&mut screen, &data, &here, "", Conversations::All(all))?.entry;
            screen.close()?;
            picked
        }
    };

    let Some(entry) = chosen else {
        return Ok(ExitCode::SUCCESS);
    };
    crate::front::going_on::mark_looked_at(&data, entry.id());
    open_entry(&entry, &here, style)
}

fn open_entry(entry: &crate::front::chats::Entry, here: &Path, style: &Style) -> io::Result<ExitCode> {
    match entry {
        crate::front::chats::Entry::Local(chat) => {
            let mut args = ChatArgs::of(&["--local", "--session", &chat.id]);
            if let Some(folder) = entry.folder_path() {
                if !chats::same_folder(&folder, here) && folder.is_dir() {
                    out_line(&style.dim(&format!(
                        "Opening in {}.",
                        crate::front::resume_list::clean_short_folder(&folder.to_string_lossy())
                    )))?;
                    args.common.workspace = Some(folder);
                }
            }
            chat::run(&args, false, style)
        }
        #[cfg(feature = "full")]
        crate::front::chats::Entry::Chat { id, .. } => chat::run(&ChatArgs::of(&["--thread", id]), false, style),
        #[cfg(feature = "full")]
        crate::front::chats::Entry::Work { work, .. } => match work_cmd::connect_work_api() {
            Ok(api) => work_cmd::attach_here(api, &work.id),
            Err(why) => emit_error(&why.user_message(), false, 1),
        },
    }
}

#[cfg(feature = "full")]
fn is_work(id: &str) -> bool {
    work_cmd::connect_work_api().is_ok_and(|api| work_cmd::is_session(api.as_ref(), id))
}

#[cfg(all(test, feature = "full"))]
/// What to open for this ID. The list has room for some Work sessions only, so Eva is asked about
/// an ID that is not in it.
fn named<'a>(list: &'a [Entry], id: &'a str, is_work: impl FnOnce(&str) -> bool) -> Result<(Kind, &'a str), String> {
    find(list, id).or_else(|msg| if is_work(id) { Ok((Kind::Work, id)) } else { Err(msg) })
}

/// The entry with this ID, or the only one whose ID starts with it (>= 4 chars).
#[allow(dead_code)]
fn find<'a>(list: &'a [Entry], id: &str) -> Result<(Kind, &'a str), String> {
    let found = |e: &'a Entry| (e.kind, e.id.as_str());
    match chats::resolve(list, |e| e.id.as_str(), |e| e.title.clone(), id) {
        chats::Match::One(i) => Ok(found(&list[i])),
        chats::Match::Many(_) => Err(format!("More than one ID starts with {id}. Write more of it.")),
        chats::Match::None => {
            #[cfg(feature = "full")]
            { Err(format!("There is no chat or Work session with the ID {id}. eva sessions lists them.")) }
            #[cfg(not(feature = "full"))]
            { Err(format!("There is no chat with the ID {id}. eva sessions lists them.")) }
        }
    }
}

/// `why` says why Eva's own chats are missing.
#[allow(dead_code)]
fn choose<'a>(list: &'a [Entry], why: Option<&str>) -> io::Result<Option<&'a Entry>> {
    let (_raw, mut screen, _) = open_terminal(false)?;
    if let Some(why) = why {
        screen.say(&format!("{why} Only the chats of this command are listed."), Paint::dim)?;
    }
    if list.is_empty() {
        screen.say("There is nothing to go on with yet. eva chat starts a chat.", Paint::dim)?;
        screen.close()?;
        return Ok(None);
    }
    let items = list.iter().map(|e| Item::new(&e.title, &e.detail)).collect();
    let chosen = screen.pick("Go on with what? Type to find one.", Picker::new(items, 0), false)?.made();
    screen.close()?;
    Ok(chosen.map(|i| &list[i[0]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "full")]
    use crate::chat::fake::FakeEva;

    #[cfg(feature = "full")]
    #[test]
    fn only_a_stopped_service_gets_a_short_terminal_notice() {
        use crate::daemon_client::DaemonError;
        let offline = || DaemonError::NotRunning("Setup details".into());
        let hint = session_notice(offline(), true);
        assert!(hint.starts_with("Showing local chats only."));
        assert!(!hint.contains("Setup details"));
        assert!(session_notice(offline(), false).starts_with("Setup details"));
        let denied = DaemonError::Unauthorized;
        let reason = denied.user_message();
        assert!(session_notice(denied, true).starts_with(&reason));
    }

    #[cfg(feature = "full")]
    fn all() -> Vec<Entry> {
        let kept = SessionListItem {
            id: "session-1797887510940-54909".into(),
            workspace: Some("/srv/demo-repo".into()),
            provider: None,
            model: Some("demo-model".into()),
            messages: 2,
            started_ms: None,
            last_used_ms: 1_797_000_000_000,
            title: Some("Count the files".into()),
            carried_from: Some("Pi".into()),
        };
        entries(&[kept], &of_eva(&FakeEva::new(false)).unwrap())
    }

    #[cfg(feature = "full")]
    #[test]
    fn chats_work_and_terminal_chats_are_one_list_with_the_newest_first() {
        let list = all();
        let kinds: Vec<Kind> = list.iter().map(|e| e.kind).collect();
        assert_eq!(kinds.iter().filter(|k| **k == Kind::Chat).count(), 2);
        assert_eq!(kinds.iter().filter(|k| **k == Kind::Work).count(), 2);
        assert!(list.windows(2).all(|w| w[0].used >= w[1].used), "{list:#?}");
        let local = list.iter().find(|e| e.kind == Kind::Local).unwrap();
        assert!(local.detail.contains("demo-model · /srv/demo-repo") && local.detail.ends_with("[from Pi]"), "{}", local.detail);
        assert!(list.iter().any(|e| e.detail.starts_with("chat · Eva · demo-repo · ")), "{list:#?}");
    }

    #[cfg(feature = "full")]
    #[test]
    fn a_chat_of_the_terminal_that_eva_shows_too_is_listed_once_and_goes_on_here() {
        let info = |id: &str, model: &str| {
            let value = serde_json::json!({"id": id, "path": "", "workspace": "/srv/demo-repo", "model": model, "message_count": 2, "last_used_ms": 5});
            serde_json::from_value::<SessionInfo>(value).unwrap()
        };
        let kept = vec![info("ws_1", "local/demo-32b"), info("ws_2", chats::NO_MODEL)];
        let (kept, eva) = once(kept, of_eva(&FakeEva::new(false)));
        assert_eq!(kept.iter().map(|info| info.id.as_str()).collect::<Vec<_>>(), ["ws_1"]);
        let kept: Vec<_> = kept.into_iter().map(|info| SessionListItem::from_info(info, None)).collect();
        let list = entries(&kept, &eva.unwrap());
        assert_eq!(list.iter().filter(|e| e.id == "ws_1").count(), 1);
        assert_eq!(find(&list, "ws_1"), Ok((Kind::Local, "ws_1")));
    }

    #[cfg(feature = "full")]
    #[test]
    fn a_work_session_that_is_not_in_the_list_opens_by_its_id() {
        let list = entries(&[], &of_eva(&FakeEva::new(false)).unwrap());
        assert_eq!(named(&list, "ws_old", |id| id == "ws_old"), Ok((Kind::Work, "ws_old")));
        assert_eq!(named(&list, "ws_1", |_| false), Ok((Kind::Work, "ws_1")));
        assert!(named(&list, "ws_none", |_| false).unwrap_err().contains("no chat or Work session with the ID ws_none"));
    }

    #[cfg(feature = "full")]
    #[test]
    fn an_old_chat_is_in_the_list_too() {
        let eva = FakeEva::new(false);
        eva.had_chats(150);
        let list = entries(&[], &of_eva(&eva).unwrap());
        assert_eq!(find(&list, "old-0149"), Ok((Kind::Chat, "old-0149")));
    }

    #[cfg(feature = "full")]
    #[test]
    fn the_list_fits_the_window() {
        let list = all();
        for columns in [40, 60, 80, 120] {
            let rows = table(&list, columns, &Style::plain());
            assert!(rows.iter().all(|r| width(r) < columns), "{columns}: {rows:#?}");
            assert!(rows.iter().any(|r| r.contains("11112222")), "{rows:#?}");
        }
    }

    #[cfg(feature = "full")]
    #[test]
    fn an_entry_is_found_by_its_id_or_a_clear_start_of_it() {
        let list = all();
        assert_eq!(find(&list, "ws_1"), Ok((Kind::Work, "ws_1")));
        assert_eq!(find(&list, "11112222-b"), Ok((Kind::Chat, "11112222-bbbb")));
        assert!(find(&list, "11112222").unwrap_err().contains("More than one"));
        assert!(find(&list, "1111").unwrap_err().contains("More than one"));
        assert!(find(&list, "zzzz").unwrap_err().contains("There is no chat"));
        assert!(find(&list, "session-1797").is_ok());
    }

    #[cfg(feature = "full")]
    #[test]
    fn active_work_ids_protects_running_waiting_open_and_needs_you_sessions() {
        let body = serde_json::json!({
            "sessions": [
                { "id": "ws_idle", "status": "idle", "live": false, "open_in_terminal": false },
                { "id": "ws_run", "status": "running", "live": true, "open_in_terminal": false },
                { "id": "ws_wait", "status": "needs_you", "live": true, "open_in_terminal": false },
                { "id": "ws_term", "status": "interrupted", "live": false, "open_in_terminal": true },
                { "id": "ws_appr", "status": "idle", "live": false, "pending_approvals_count": 1 },
                { "id": "ws_ques", "status": "idle", "live": false, "pending_questions_count": 2 }
            ],
            "needs_you": [
                { "session_id": "ws_needs_only", "kind": "question" }
            ]
        });
        let ids = active_work_ids_from_value(&body);
        assert!(!ids.contains("ws_idle"));
        for keep in ["ws_run", "ws_wait", "ws_term", "ws_appr", "ws_ques", "ws_needs_only"] {
            assert!(ids.contains(keep), "must protect {keep}: {ids:?}");
        }
    }

    #[cfg(not(feature = "full"))]
    #[test]
    fn local_sessions_are_listed_and_found_by_id_prefix() {
        let kept = vec![
            SessionListItem {
                id: "session-1797887510940-54909".into(),
                workspace: Some("/srv/demo-repo".into()),
                provider: None,
                model: Some("demo-model".into()),
                messages: 2,
                started_ms: None,
                last_used_ms: 1_797_000_000_000,
                title: Some("Count the files".into()),
                carried_from: Some("Pi".into()),
            },
            SessionListItem {
                id: "session-1797887510940-99999".into(),
                workspace: Some("/srv/demo-repo".into()),
                provider: None,
                model: Some("demo-model".into()),
                messages: 4,
                started_ms: None,
                last_used_ms: 1_798_000_000_000,
                title: Some("Newer chat".into()),
                carried_from: None,
            },
        ];
        let list = entries_local(&kept);
        assert_eq!(list[0].id, "session-1797887510940-99999");
        assert_eq!(find(&list, "session-1797887510940-549"), Ok((Kind::Local, "session-1797887510940-54909")));
        assert!(find(&list, "session-1797").unwrap_err().contains("More than one"));
        assert!(find(&list, "missing-id").unwrap_err().contains("There is no chat"));
        for columns in [40, 80, 120] {
            let rows = table(&list, columns, &Style::plain());
            assert!(rows.iter().all(|r| width(r) < columns), "{columns}: {rows:#?}");
        }
    }
}

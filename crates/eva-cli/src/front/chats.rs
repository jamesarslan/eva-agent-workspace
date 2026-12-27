//! The one list of earlier conversations: folder chats, chats with the running Eva, and Work
//! sessions, newest first, plus search across all three.

#[cfg(feature = "full")]
use crate::base::joined;
#[cfg(feature = "full")]
use crate::chat::api::{encode, text, ChatApi, LocalEva};
#[cfg(feature = "full")]
use crate::chat::{since_text, talk::agents, ChatArgs};
use crate::chat::since;
#[cfg(feature = "full")]
use crate::daemon_client::DaemonClient;
#[cfg(feature = "full")]
use crate::front::models;
use crate::ConfiguredLane;
#[cfg(feature = "full")]
use crate::home::data::{Overview, Work};
use eva_agent::chats;
use eva_harness::Glance;
use eva_harness::{Message as Said, SessionRecord};
#[cfg(feature = "full")]
use eva_tui::History;
#[cfg(test)]
use eva_tui::{Row, Table};
use eva_tui::{Item, Keys, Screen};
#[cfg(feature = "full")]
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
#[cfg(feature = "full")]
use std::path::PathBuf;

#[cfg(feature = "full")]
const CHATS: usize = 100;
const SEARCH_LIMIT: usize = 40;
const LINE_CHARS: usize = 160;

/// One earlier conversation across folder chats, chats with the running Eva, and Work sessions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    /// Kept in a file on this computer (`work-native/*.jsonl` or `sessions/*.jsonl`).
    Local(Glance),
    #[cfg(feature = "full")]
    /// A chat with an agent of the running Eva.
    Chat {
        id: String,
        title: String,
        agent: String,
        agent_name: String,
        project_name: String,
        folder: Option<PathBuf>,
        updated: String,
        used_ms: u64,
        archived: bool,
    },
    #[cfg(feature = "full")]
    /// A Work session of the running Eva.
    Work {
        work: Work,
        folder: Option<PathBuf>,
        used_ms: u64,
    },
}

impl Entry {
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Local(chat) => &chat.id,
            #[cfg(feature = "full")]
            Self::Chat { id, .. } => id,
            #[cfg(feature = "full")]
            Self::Work { work, .. } => &work.id,
        }
    }

    pub(crate) fn title(&self) -> String {
        match self {
            Self::Local(chat) => title(chat),
            #[cfg(feature = "full")]
            Self::Chat { title, .. } => title.clone(),
            #[cfg(feature = "full")]
            Self::Work { work, .. } => work.title.clone(),
        }
    }

    pub(crate) fn used_ms(&self) -> u64 {
        match self {
            Self::Local(chat) => chat.used_ms,
            #[cfg(feature = "full")]
            Self::Chat { used_ms, .. } | Self::Work { used_ms, .. } => *used_ms,
        }
    }

    /// Folder path of this conversation, when known.
    pub(crate) fn folder_path(&self) -> Option<std::path::PathBuf> {
        match self {
            Self::Local(chat) => chat.workspace.as_deref().map(|p| std::path::PathBuf::from(chats::clean_folder_str(p))),
            #[cfg(feature = "full")]
            Self::Chat { folder, .. } => folder.clone(),
            #[cfg(feature = "full")]
            Self::Work { work, folder, .. } => {
                if !work.cwd.is_empty() {
                    Some(std::path::PathBuf::from(chats::clean_folder_str(&work.cwd)))
                } else {
                    folder.clone()
                }
            }
        }
    }

    /// Short display label of the folder.
    pub(crate) fn folder_label(&self) -> Option<String> {
        match self {
            Self::Local(chat) => chat.workspace.as_deref().map(super::resume_list::clean_short_folder),
            #[cfg(feature = "full")]
            Self::Chat { project_name, folder, .. } => {
                if !project_name.is_empty() {
                    Some(project_name.clone())
                } else {
                    folder.as_deref().map(|p| super::resume_list::clean_short_folder(&p.to_string_lossy()))
                }
            }
            #[cfg(feature = "full")]
            Self::Work { work, folder, .. } => {
                if !work.project_name.is_empty() {
                    Some(work.project_name.clone())
                } else if !work.cwd.is_empty() {
                    Some(super::resume_list::clean_short_folder(&work.cwd))
                } else {
                    folder.as_deref().map(|p| super::resume_list::clean_short_folder(&p.to_string_lossy()))
                }
            }
        }
    }

    pub(crate) fn when_label(&self) -> String {
        match self {
            Self::Local(chat) => since(chat.used_ms / 1000),
            #[cfg(feature = "full")]
            Self::Chat { updated, .. } => since_text(updated),
            #[cfg(feature = "full")]
            Self::Work { work, .. } => since_text(&work.updated),
        }
    }

    pub(crate) fn model_label(&self, lanes: &[ConfiguredLane]) -> String {
        match self {
            Self::Local(chat) => super::resume_list::local_model_label(chat, lanes),
            #[cfg(feature = "full")]
            Self::Chat { agent_name, .. } => format!("chat · {agent_name}"),
            #[cfg(feature = "full")]
            Self::Work { work, .. } => {
                if !work.model.is_empty() {
                    format!("{} · {}", work.state, work.model)
                } else {
                    format!("Work · {}", work.state)
                }
            }
        }
    }

    pub(crate) fn is_run(&self) -> bool {
        match self {
            Self::Local(chat) => chats::meta_of(&chat.file).is_run(),
            #[cfg(feature = "full")]
            Self::Work { work, .. } => {
                chats::file_of(&crate::eva_data_dir(), &work.id).is_some_and(|f| chats::meta_of(&f).is_run())
            }
            #[cfg(feature = "full")]
            Self::Chat { .. } => false,
        }
    }

    pub(crate) fn put_away_input(&self) -> chats::PutAwayInput {
        match self {
            Self::Local(chat) => {
                let meta = chats::meta_of(&chat.file);
                let held_open = chat
                    .file
                    .parent()
                    .is_some_and(|dir| eva_harness::holder(dir, &chat.id).is_some());
                chats::PutAwayInput {
                    used_secs: chat.used_ms / 1000,
                    restored_secs: meta.restored_at,
                    is_run: meta.is_run(),
                    pinned: meta.pinned,
                    active: held_open,
                    waiting: false,
                    explicitly_archived: meta.archived_at.is_some(),
                    finished_unseen: false,
                }
            }
            #[cfg(feature = "full")]
            Self::Chat { used_ms, archived, .. } => chats::PutAwayInput {
                used_secs: *used_ms / 1000,
                explicitly_archived: *archived,
                ..Default::default()
            },
            #[cfg(feature = "full")]
            Self::Work { work, used_ms, .. } => {
                let meta = chats::file_of(&crate::eva_data_dir(), &work.id).map(|f| chats::meta_of(&f)).unwrap_or_default();
                chats::PutAwayInput {
                    used_secs: *used_ms / 1000,
                    restored_secs: meta.restored_at,
                    is_run: meta.is_run(),
                    pinned: meta.pinned,
                    active: work.running() || work.state == "in a terminal",
                    waiting: work.waiting(),
                    explicitly_archived: work.archived || meta.archived_at.is_some(),
                    finished_unseen: false,
                }
            }
        }
    }

    pub(crate) fn mark_archived_in_memory(&mut self, archived: bool, _now: u64) {
        #[cfg(feature = "full")]
        match self {
            Self::Local(_) => {}
            Self::Chat { archived: flag, .. } => *flag = archived,
            Self::Work { work, .. } => work.archived = archived,
        }
        #[cfg(not(feature = "full"))]
        let _ = archived;
    }

    /// Whether this conversation belongs to `folder`.
    pub(crate) fn in_folder(&self, folder: &Path) -> bool {
        let fits = |path: &Path| chats::same_folder(path, folder);
        match self {
            Self::Local(chat) => chat.workspace.as_deref().is_some_and(|at| fits(Path::new(at))),
            #[cfg(feature = "full")]
            Self::Chat { folder, .. } => folder.as_deref().is_some_and(fits),
            #[cfg(feature = "full")]
            Self::Work { work, folder, .. } => {
                (!work.cwd.is_empty() && fits(Path::new(&work.cwd))) || folder.as_deref().is_some_and(fits)
            }
        }
    }

    #[cfg(feature = "full")]
    fn item(&self, lanes: &[ConfiguredLane]) -> Item {
        let detail = match self {
            Self::Local(chat) => {
                let model = self.model_label(lanes);
                let place = chat.workspace.as_deref().map(|path| crate::chat::short_folder(Path::new(path))).unwrap_or_default();
                joined(&["terminal chat", &model, &place, &since(chat.used_ms / 1000)])
            }
            Self::Chat { agent_name, project_name, updated, .. } => {
                joined(&[&format!("chat with {agent_name}"), project_name, &since_text(updated)])
            }
            Self::Work { work, .. } => format!("Work · {}", work.detail()),
        };
        Item::new(self.title(), detail)
    }

    #[cfg(test)]
    fn row(&self, everywhere: bool, lanes: &[ConfiguredLane]) -> Row {
        let title_room = if everywhere { 36 } else { 48 };
        match self {
            Self::Local(chat) => {
                let model = self.model_label(lanes);
                let place = if everywhere {
                    chat.workspace.as_deref().map(|path| eva_tui::clip_start(&crate::chat::short_folder(Path::new(path)), 24)).unwrap_or_default()
                } else {
                    String::new()
                };
                Row::new(&[&eva_tui::clip(&title(chat), title_room), &since(chat.used_ms / 1000), &eva_tui::clip(&model, 20), &place])
            }
            #[cfg(feature = "full")]
            Self::Chat { title, agent_name, project_name, updated, .. } => {
                let place = if everywhere { project_name.as_str() } else { "" };
                Row::new(&[&eva_tui::clip(title, title_room), &since_text(updated), &format!("chat with {agent_name}"), place])
            }
            #[cfg(feature = "full")]
            Self::Work { work, .. } => {
                let place = if everywhere { work.project_name.as_str() } else { "" };
                Row::new(&[&eva_tui::clip(&work.title, title_room), &since_text(&work.updated), &format!("Work · {}", work.state), place])
            }
        }
    }
}

#[cfg(feature = "full")]
fn time_ms(rfc3339: &str) -> u64 {
    chrono::DateTime::parse_from_rfc3339(rfc3339.trim())
        .ok()
        .and_then(|t| u64::try_from(t.timestamp_millis()).ok())
        .unwrap_or(0)
}

#[cfg(feature = "full")]
fn ms_to_rfc3339(ms: u64) -> String {
    i64::try_from(ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

/// All of them for a list, with the names that the person gave to models.
#[cfg(feature = "full")]
pub(crate) fn items(entries: &[Entry]) -> Vec<Item> {
    let lanes = models::lanes(&crate::eva_data_dir());
    entries.iter().map(|entry| entry.item(&lanes)).collect()
}

pub(crate) fn title(chat: &Glance) -> String {
    chat.title.clone().unwrap_or_else(|| "Chat without a title".into())
}

/// The chats of this folder in which something was said, the newest first.
pub(crate) fn of_folder(data: &Path, folder: &Path) -> Vec<Glance> {
    chats::all(data).into_iter().filter(|chat| chat.title.is_some()).filter(chats::of_folder(folder)).collect()
}

/// Combine local folder chats with the running Eva's chats and Work sessions, each conversation
/// once, newest first.
#[cfg(feature = "full")]
pub(crate) fn merge(local: Vec<Glance>, eva: Option<&Overview>) -> Vec<Entry> {
    let mut entries = Vec::new();
    let Some(eva) = eva else {
        entries.extend(local.into_iter().filter(|chat| chat.title.is_some()).map(Entry::Local));
        entries.sort_by(|a, b| b.used_ms().cmp(&a.used_ms()).then_with(|| b.id().cmp(a.id())));
        return entries;
    };
    let projects: HashMap<&str, (&str, &Path)> =
        eva.projects.iter().map(|p| (p.id.as_str(), (p.name.as_str(), p.folder.as_path()))).collect();
    let work_by_id: HashMap<&str, &Work> = eva.work.iter().map(|w| (w.id.as_str(), w)).collect();
    let mut taken_work: HashSet<String> = HashSet::new();
    for mut chat in local.into_iter().filter(|chat| chat.title.is_some()) {
        // Daemon-owned Work sessions carry NO_MODEL in their work-native file and come from eva.work
        // so their renamed title and current state stay authoritative.
        if chat.model.as_deref() == Some(chats::NO_MODEL) {
            continue;
        }
        if let Some(work) = work_by_id.get(chat.id.as_str()) {
            // If eva-d is actively working on this session (e.g. handed off via Ctrl+B / --background),
            // represent it as Entry::Work so resuming opens it live instead of hitting the file lock.
            if work.live_work() {
                continue;
            }
            if !chat.file.with_extension("name").exists() && !work.title.is_empty() && work.title != "Work session" {
                chat.title = Some(work.title.clone());
            }
            taken_work.insert(chat.id.clone());
        }
        entries.push(Entry::Local(chat));
    }
    for work in &eva.work {
        if taken_work.contains(&work.id) {
            continue;
        }
        let folder = projects
            .get(work.project.as_str())
            .map(|(_, f)| (*f).to_path_buf())
            .or_else(|| (!work.cwd.is_empty()).then(|| PathBuf::from(&work.cwd)));
        let used_ms = time_ms(&work.updated);
        entries.push(Entry::Work { work: work.clone(), folder, used_ms });
    }
    for chat in &eva.chats {
        let (project_name, folder) = projects
            .get(chat.project.as_str())
            .map(|(name, f)| ((*name).to_string(), Some((*f).to_path_buf())))
            .unwrap_or_default();
        let used_ms = time_ms(&chat.updated);
        entries.push(Entry::Chat {
            id: chat.id.clone(),
            title: chat.title.clone(),
            agent: chat.agent.clone(),
            agent_name: chat.agent_name.clone(),
            project_name,
            folder,
            updated: chat.updated.clone(),
            used_ms,
            archived: false,
        });
    }
    entries.sort_by(|a, b| b.used_ms().cmp(&a.used_ms()).then_with(|| b.id().cmp(a.id())));
    entries
}

#[cfg(not(feature = "full"))]
pub(crate) fn merge(local: Vec<Glance>) -> Vec<Entry> {
    local.into_iter().filter(|chat| chat.title.is_some()).map(Entry::Local).collect()
}

/// Load the unified list from disk and, when the running Eva answers, from her too.
#[cfg(feature = "full")]
pub(crate) fn load_all(data: &Path, eva: Option<&dyn ChatApi>) -> Vec<Entry> {
    let (local, overview) = std::thread::scope(|s| {
        let local = s.spawn(|| chats::all(data));
        let overview = s.spawn(|| match eva {
            Some(api) => Overview::load(api, CHATS).ok(),
            None if data.join("secrets.env").exists() => {
                DaemonClient::connect_to(data).ok().and_then(|client| Overview::load(&LocalEva(client), CHATS).ok())
            }
            None => None,
        });
        (local.join().unwrap_or_default(), overview.join().unwrap_or(None))
    });
    merge(local, overview.as_ref())
}

/// Open a folder chat on an already-open screen, returning cleanly when the person leaves it.
#[cfg(feature = "full")]
pub(crate) fn open_local<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    history: &History,
    id: &str,
    folder: Option<PathBuf>,
) -> io::Result<()> {
    let mut args = ChatArgs::of(&["--local", "--session", id]).common;
    args.workspace = folder.filter(|p| p.is_dir());
    crate::front::enter(screen, history, crate::front::Ask { args, which: crate::front::Which::Named(id.into()), first: None, model: None })
}

/// Let the person choose a chat to go on with. `find` narrows the list from the start.
#[allow(dead_code)]
pub(crate) fn choose<K: Keys, W: Write>(screen: &mut Screen<K, W>, data: &Path, folder: &Path, find: &str) -> io::Result<Option<Entry>> {
    use super::resume_list::Conversations;
    super::resume_list::choose(screen, data, folder, find, Conversations::Load).map(|c| c.entry)
}

#[cfg(feature = "full")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FoundKind {
    Chat { agent: String },
    Work,
    Local { folder: Option<PathBuf> },
}

#[cfg(feature = "full")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FoundChat {
    pub(crate) kind: FoundKind,
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) line: String,
    pub(crate) about: String,
    pub(crate) created_at: String,
    pub(crate) used_ms: u64,
}

#[cfg(feature = "full")]
impl FoundChat {
    pub(crate) fn item(&self) -> Item {
        Item::new(&self.title, joined(&[&self.about, &self.line, &since_text(&self.created_at)]))
    }
}

#[cfg(feature = "full")]
/// Search chats with the running Eva, Work sessions, and local folder chats for every word in `words`.
pub(crate) fn find_all(data: &Path, eva: &dyn ChatApi, words: &str) -> Result<Vec<FoundChat>, String> {
    let terms: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    if terms.is_empty() {
        return Ok(Vec::new());
    }
    let (chat_hits, work_hits, local_hits) = std::thread::scope(|s| {
        let chat_hits = s.spawn(|| search_eva_chats(eva, words));
        let work_hits = s.spawn(|| search_work(eva, words));
        let local_hits = s.spawn(|| search_local(data, &terms));
        (
            chat_hits.join().unwrap_or_else(|_| Err("Search failed.".into())),
            work_hits.join().unwrap_or(None),
            local_hits.join().unwrap_or_default(),
        )
    });
    let mut all = chat_hits?;
    let mut seen: HashSet<String> = all.iter().map(|h| h.id.clone()).collect();
    let work_ok = work_hits.is_some();
    if let Some(work_hits) = work_hits {
        for hit in work_hits {
            if seen.insert(hit.id.clone()) {
                all.push(hit);
            }
        }
    }
    for (is_daemon_work, hit) in local_hits {
        if work_ok && is_daemon_work {
            continue;
        }
        if seen.insert(hit.id.clone()) {
            all.push(hit);
        }
    }
    all.sort_by(|a, b| b.used_ms.cmp(&a.used_ms).then_with(|| b.id.cmp(&a.id)));
    all.truncate(SEARCH_LIMIT);
    Ok(all)
}

#[cfg(feature = "full")]
fn search_eva_chats(eva: &dyn ChatApi, words: &str) -> Result<Vec<FoundChat>, String> {
    let list = agents(eva).map_err(|e| e.message)?;
    let enabled: Vec<_> = list.into_iter().filter(|a| a.enabled).collect();
    let answers = std::thread::scope(|s| {
        let jobs: Vec<_> = enabled
            .iter()
            .map(|agent| {
                s.spawn(move || {
                    let path = format!("/api/dots/{}/chat/search?q={}", encode(&agent.id), encode(words));
                    (agent, eva.get(&path))
                })
            })
            .collect();
        jobs.into_iter().filter_map(|h| h.join().ok()).collect::<Vec<_>>()
    });
    let mut hits = Vec::new();
    for (agent, answer) in answers {
        let body = match answer {
            Ok(body) => body,
            Err(e) if e.status == 404 => continue,
            Err(e) => return Err(e.message),
        };
        for row in body["found"].as_array().into_iter().flatten() {
            let created_at = text(row, "created_at").to_string();
            let title = text(row, "title");
            hits.push(FoundChat {
                kind: FoundKind::Chat { agent: agent.id.clone() },
                id: text(row, "thread_id").into(),
                title: if title.is_empty() { "Chat without a title".into() } else { title.into() },
                line: text(row, "line").into(),
                about: format!("chat with {}", agent.name),
                used_ms: time_ms(&created_at),
                created_at,
            });
        }
    }
    Ok(hits)
}

#[cfg(feature = "full")]
fn search_work(eva: &dyn ChatApi, words: &str) -> Option<Vec<FoundChat>> {
    let path = format!("/api/local/work-sessions/search?q={}", encode(words));
    let body = eva.get(&path).ok()?;
    let rows = body["found"].as_array()?;
    let mut hits = Vec::new();
    for row in rows {
        let of_terminal = text(row, "kept_by") == "terminal" || row["open_in_terminal"] == true;
        let project = text(row, "project_name");
        let about = if of_terminal {
            "terminal chat".into()
        } else if project.is_empty() {
            "Work".into()
        } else {
            format!("Work in {project}")
        };
        let created_at = text(row, "created_at").to_string();
        let title = text(row, "title");
        let cwd = text(row, "cwd");
        let folder = (!cwd.is_empty()).then(|| PathBuf::from(cwd));
        hits.push(FoundChat {
            kind: if of_terminal { FoundKind::Local { folder } } else { FoundKind::Work },
            id: text(row, "id").into(),
            title: if title.is_empty() { "Work session".into() } else { title.into() },
            line: text(row, "line").into(),
            about,
            used_ms: time_ms(&created_at),
            created_at,
        });
    }
    Some(hits)
}

#[cfg(feature = "full")]
fn search_local(data: &Path, terms: &[String]) -> Vec<(bool, FoundChat)> {
    let mut hits = Vec::new();
    for chat in chats::all(data).into_iter().filter(|c| c.title.is_some()) {
        let is_daemon_work = chat.model.as_deref() == Some(chats::NO_MODEL);
        let Some((line, ts_ms)) = match_local_file(&chat, terms) else { continue };
        let used_ms = if ts_ms > 0 { ts_ms } else { chat.used_ms };
        let folder = chat.workspace.as_deref().map(PathBuf::from);
        hits.push((
            is_daemon_work,
            FoundChat {
                kind: FoundKind::Local { folder },
                id: chat.id.clone(),
                title: title(&chat),
                line,
                about: "terminal chat".into(),
                created_at: ms_to_rfc3339(used_ms),
                used_ms,
            },
        ));
        if hits.len() == SEARCH_LIMIT {
            break;
        }
    }
    hits
}

/// A match in an earlier chat of this folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FolderHit {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) line: String,
    pub(crate) used_ms: u64,
}

impl FolderHit {
    pub(crate) fn item(&self) -> Item {
        let ago = since(self.used_ms);
        let detail = if ago.is_empty() { self.line.clone() } else { format!("{ago} · {}", self.line) };
        Item::new(&self.title, detail)
    }
}

/// Search earlier chats of this folder for every word in `words`.
pub(crate) fn find_in_folder(data: &Path, folder: &Path, words: &str) -> Vec<FolderHit> {
    let terms: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for chat in of_folder(data, folder) {
        let Some((line, ts_ms)) = match_local_file(&chat, &terms) else { continue };
        let used_ms = if ts_ms > 0 { ts_ms } else { chat.used_ms };
        hits.push(FolderHit { id: chat.id.clone(), title: title(&chat), line, used_ms });
        if hits.len() == SEARCH_LIMIT {
            break;
        }
    }
    hits.sort_by(|a, b| b.used_ms.cmp(&a.used_ms).then_with(|| b.id.cmp(&a.id)));
    hits
}

fn match_local_file(chat: &Glance, terms: &[String]) -> Option<(String, u64)> {
    let mut best: Option<(String, u64)> = None;
    if let Ok(file) = std::fs::File::open(&chat.file) {
        for raw in BufReader::new(file).lines().map_while(Result::ok) {
            let lower = raw.to_lowercase();
            if !terms.iter().all(|w| lower.contains(w.as_str())) {
                continue;
            }
            if let Ok(SessionRecord::Message { timestamp_ms, message, .. }) = SessionRecord::read(raw.trim()) {
                let text = match message {
                    Said::User { content, .. } if message.begins_job() => content.to_string(),
                    Said::Assistant { content, .. } => content.to_string(),
                    _ => continue,
                };
                let text_lower = text.to_lowercase();
                if terms.iter().all(|w| text_lower.contains(w.as_str())) {
                    best = Some((snippet(&text, terms), timestamp_ms));
                }
            }
        }
    }
    if best.is_some() {
        return best;
    }
    let name = title(chat);
    let lower = name.to_lowercase();
    terms.iter().all(|w| lower.contains(w.as_str())).then_some((name, chat.used_ms))
}

fn snippet(content: &str, words: &[String]) -> String {
    let hits = |line: &str| {
        let lower = line.to_lowercase();
        words.iter().filter(|w| lower.contains(w.as_str())).count()
    };
    let mut best = ("", 0);
    for line in content.lines() {
        let count = hits(line);
        if count > best.1 {
            best = (line.trim(), count);
        }
    }
    let line = best.0;
    if line.chars().count() <= LINE_CHARS {
        return line.to_string();
    }
    let lower = line.to_lowercase();
    let first = words.iter().filter_map(|w| lower.find(w.as_str())).min().unwrap_or(0);
    let start = lower[..first].chars().count().saturating_sub(LINE_CHARS / 4);
    let cut: String = line.chars().skip(start).take(LINE_CHARS).collect();
    let more = start + LINE_CHARS < line.chars().count();
    format!("{}{}{}", if start > 0 { "…" } else { "" }, cut.trim(), if more { "…" } else { "" })
}

#[cfg(feature = "full")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::fake::FakeEva;
    use eva_harness::Session;

    #[test]
    fn merge_combines_local_chats_and_work_once_with_renamed_titles_and_folder_filter() {
        let data = tempfile::tempdir().unwrap();
        let repo = Path::new("/home/user/demo-repo");
        // Terminal chat (model != NO_MODEL) + daemon Work transcript (model == NO_MODEL).
        let (mut local_chat, _h) = chats::create(data.path(), &repo.to_string_lossy(), "terminal").unwrap();
        local_chat.use_model("local/demo", Default::default()).unwrap();
        local_chat.append_message(Said::user("Local folder question")).unwrap();
        let mut work_file = Session::create_in(data.path().join("work-native"), "ws_2", repo.to_string_lossy().as_ref()).unwrap();
        work_file.use_model(chats::NO_MODEL, Default::default()).unwrap();
        work_file.append_message(Said::user("Old unrenamed title")).unwrap();

        let overview = Overview::load(&FakeEva::new(false), 20).unwrap();
        let all = merge(chats::all(data.path()), Some(&overview));
        let titles: Vec<String> = all.iter().map(Entry::title).collect();
        // Local chat, daemon Work session (with SQLite title "Tidy the notes", NOT "Old unrenamed title"),
        // and Eva's chats are all in one list, deduplicated.
        assert!(titles.contains(&"Local folder question".to_string()), "{titles:?}");
        assert!(titles.contains(&"Tidy the notes".to_string()), "{titles:?}");
        assert!(!titles.contains(&"Old unrenamed title".to_string()), "{titles:?}");
        assert!(titles.contains(&"Write shop.txt".to_string()), "{titles:?}");
        assert!(titles.contains(&"Say hello".to_string()), "{titles:?}");
        assert_eq!(all.iter().filter(|e| e.id() == "ws_2").count(), 1);
        // Folder filter keeps chats in demo-repo (local + Work + Eva chat of demo-repo) and hides chats without a project.
        let in_repo: Vec<String> = all.iter().filter(|e| e.in_folder(repo)).map(Entry::title).collect();
        assert!(in_repo.contains(&"Local folder question".to_string()), "{in_repo:?}");
        assert!(in_repo.contains(&"Tidy the notes".to_string()), "{in_repo:?}");
        assert!(in_repo.contains(&"Write shop.txt".to_string()), "{in_repo:?}");
        assert!(!in_repo.contains(&"Say hello".to_string()), "{in_repo:?}");
    }

    #[test]
    fn find_all_searches_local_files_eva_chats_and_work_sessions() {
        let data = tempfile::tempdir().unwrap();
        let (mut local_chat, _h) = chats::create(data.path(), "/home/user/demo-repo", "terminal").unwrap();
        local_chat.use_model("local/demo", Default::default()).unwrap();
        local_chat.append_message(Said::user("Findable PLAIN_TOKEN_42 here")).unwrap();

        let eva = FakeEva::new(false);
        let hits = find_all(data.path(), &eva, "PLAIN_TOKEN_42").unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].id, local_chat.id());
        assert!(matches!(hits[0].kind, FoundKind::Local { .. }));
        assert!(hits[0].line.contains("PLAIN_TOKEN_42"));

        let work_hits = find_all(data.path(), &eva, "Tidy").unwrap();
        assert!(work_hits.iter().any(|h| h.id == "ws_2" && matches!(h.kind, FoundKind::Work)), "{work_hits:?}");

        let chat_hits = find_all(data.path(), &eva, "shop.txt").unwrap();
        assert!(chat_hits.iter().any(|h| h.id == "11112222-aaaa" && matches!(h.kind, FoundKind::Chat { .. })), "{chat_hits:?}");
    }
}

#[cfg(test)]
mod row_tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn all_folders_keeps_folder_and_model_when_the_path_is_long() {
        let chat = Glance {
            file: PathBuf::from("/home/user/data/chats/c1.jsonl"),
            id: "c1".into(),
            workspace: Some("/home/user/very/deep/nested/workspace/path/with/many/parts/demo-shop".into()),
            model: Some("demo:gemini-4-neon".into()),
            lane: None,
            title: Some("Do you remember the word TWO from before? Answer with just ONE word.".into()),
            used_ms: chrono::Utc::now().timestamp_millis().max(0) as u64,
        };
        let table = Table {
            title: "Chats in all folders".into(),
            rows: vec![Entry::Local(chat).row(true, &[])],
            gives_way: vec![2, 3],
            ..Table::default()
        };
        let wide: Vec<String> = table.view(110, 12).iter().map(eva_tui::Line::plain).collect();
        assert!(wide[1].contains("gemini-4-neon") && wide[1].contains("demo-shop") && wide[1].contains('…'), "{wide:?}");
        let narrow: Vec<String> = table.view(80, 12).iter().map(eva_tui::Line::plain).collect();
        assert!(narrow[1].contains("demo-shop"), "{narrow:?}");
    }

    #[test]
    fn find_in_folder_searches_only_chats_of_that_folder() {
        let data = tempfile::tempdir().unwrap();
        let here = data.path().join("demo-repo");
        let other = data.path().join("other-repo");
        std::fs::create_dir_all(&here).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let (mut s1, _h1) = chats::create(data.path(), &here.to_string_lossy(), "terminal").unwrap();
        s1.use_model("local/demo", Default::default()).unwrap();
        s1.append_message(Said::user("Fix the copper kettle pricing")).unwrap();
        s1.append_message(Said::assistant("Updated the kettle rounding.", None, Vec::new())).unwrap();
        let id1 = s1.id().to_string();

        let (mut s2, _h2) = chats::create(data.path(), &other.to_string_lossy(), "terminal").unwrap();
        s2.use_model("local/demo", Default::default()).unwrap();
        s2.append_message(Said::user("Fix the copper kettle elsewhere")).unwrap();

        let hits = find_in_folder(data.path(), &here, "copper kettle");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, id1);
        assert!(hits[0].line.contains("copper kettle"));
        assert!(find_in_folder(data.path(), &here, "missing word").is_empty());
    }
}

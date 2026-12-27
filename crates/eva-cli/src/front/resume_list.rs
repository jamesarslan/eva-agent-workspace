//! Unified list, folding, filtering, archive/undo, end-of-session summaries, and `--clean` for
//! `eva resume`, `/resume`, and `eva sessions`.

use super::chats::{title as local_title, Entry};
use super::models;
use crate::chat::short_folder;
use crate::harness_cmd::decode_session_model;
use crate::{settings_cmd, ConfiguredLane, Style};
use eva_agent::chats::{
    self, display_id, format_bytes, meta_of, parse_age_secs, short_id, should_put_away,
    PutAwayAfter,
};
use eva_tui::{clip, clip_start, pad, width, Choice, Keys, Paint, Row, Screen, Signs, Table, Took};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, TryRecvError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Current unix seconds.
pub(crate) fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// ------------------------------------------------------------------------------------------------
// 1. End-of-chat and end-of-`eva run` summaries
// ------------------------------------------------------------------------------------------------

/// Two dim rows at the end of a folder chat, commands in accent colour, chat name first:
///   Greeting and first look · ws_b1eb
///   eva resume b1eb  go on · eva resume  all conversations
pub(crate) fn end_of_chat_lines(
    title: Option<&str>,
    full_id: &str,
    all_ids: &[String],
    style: &Style,
    signs: Signs,
) -> [String; 2] {
    let short = short_id(full_id, all_ids.iter().map(String::as_str));
    let shown_id = display_id(full_id, &short);
    let sep = signs.write(" · ");
    let row1 = match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(name) => style.dim(&format!("{name}{sep}{shown_id}")),
        None => style.dim(&shown_id),
    };
    let row2 = format!(
        "{}  {}{}{}  {}",
        style.accent(&format!("eva resume {short}")),
        style.dim("go on"),
        style.dim(&sep),
        style.accent("eva resume"),
        style.dim("all conversations"),
    );
    [row1, row2]
}

/// One row on stderr at the end of `eva run` at a terminal:
///   Go on: eva resume a3be · or eva run -c "…"
pub(crate) fn end_of_run_line(
    full_id: &str,
    all_ids: &[String],
    style: &Style,
    signs: Signs,
) -> String {
    let short = short_id(full_id, all_ids.iter().map(String::as_str));
    let sep = signs.write(" · ");
    let dots = signs.write("…");
    format!(
        "{} {}{}{} {}",
        style.dim("Go on:"),
        style.accent(&format!("eva resume {short}")),
        style.dim(&sep),
        style.dim("or"),
        style.accent(&format!("eva run -c \"{dots}\"")),
    )
}

/// Collect all known local session IDs (fast stem scan) for short-id disambiguation.
pub(crate) fn all_local_ids(data: &Path) -> Vec<String> {
    let mut ids = Vec::new();
    for dir in ["work-native", "sessions"] {
        for entry in std::fs::read_dir(data.join(dir)).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "jsonl") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    ids.push(stem.to_string());
                }
            }
        }
    }
    ids
}

// ------------------------------------------------------------------------------------------------
// 3 & 4. Ordering, folding ("N runs …", "Put away (N)"), filtering, archive + undo
// ------------------------------------------------------------------------------------------------

/// One visible item in the resume / sessions list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DisplayItem {
    /// A conversation entry (index into `all` slice).
    Chat(usize),
    /// Folded `eva run` conversations row: `"12 runs …"`.
    RunsFold(usize),
    /// Folded put-away (archived) conversations row: `"Put away (34)"`.
    PutAwayFold(usize),
}

/// Classification of every conversation for ordering and folding.
#[derive(Clone, Debug)]
pub(crate) struct Buckets {
    /// Active non-run conversations: this folder first, then other folders (newest first in each).
    pub(crate) main: Vec<usize>,
    /// Active `eva run` conversations: this folder first, then other folders.
    pub(crate) runs: Vec<usize>,
    /// Put-away (archived) conversations (newest first).
    pub(crate) put_away: Vec<usize>,
}

/// Partition `entries` using the unified `should_put_away` rule and folder priority.
pub(crate) fn bucketize(
    entries: &[Entry],
    folder: &Path,
    put_away_after: PutAwayAfter,
    now: u64,
    unseen_finished: &std::collections::HashSet<String>,
) -> Buckets {
    let mut here_main = Vec::new();
    let mut other_main = Vec::new();
    let mut here_runs = Vec::new();
    let mut other_runs = Vec::new();
    let mut put_away = Vec::new();

    for (i, entry) in entries.iter().enumerate() {
        let mut input = entry.put_away_input();
        if unseen_finished.contains(entry.id()) {
            input.finished_unseen = true;
        }
        if should_put_away(&input, put_away_after, now) {
            put_away.push(i);
            continue;
        }
        let in_here = entry.in_folder(folder);
        if input.is_run {
            if in_here {
                here_runs.push(i);
            } else {
                other_runs.push(i);
            }
        } else if in_here {
            here_main.push(i);
        } else {
            other_main.push(i);
        }
    }

    let sort_newest = |list: &mut Vec<usize>| {
        list.sort_by(|&a, &b| entries[b].used_ms().cmp(&entries[a].used_ms()).then_with(|| entries[b].id().cmp(entries[a].id())));
    };
    sort_newest(&mut here_main);
    sort_newest(&mut other_main);
    sort_newest(&mut here_runs);
    sort_newest(&mut other_runs);
    sort_newest(&mut put_away);

    here_main.extend(other_main);
    here_runs.extend(other_runs);
    Buckets { main: here_main, runs: here_runs, put_away }
}

/// Build the visible row list given expansion toggles and whether the user is actively filtering.
/// When `searching` is true, runs and put-away conversations are included directly so search finds them!
pub(crate) fn visible_items(
    buckets: &Buckets,
    runs_open: bool,
    put_away_open: bool,
    searching: bool,
) -> Vec<DisplayItem> {
    let mut out = Vec::with_capacity(buckets.main.len() + buckets.runs.len() + buckets.put_away.len() + 2);
    for &i in &buckets.main {
        out.push(DisplayItem::Chat(i));
    }
    if searching {
        for &i in &buckets.runs {
            out.push(DisplayItem::Chat(i));
        }
        for &i in &buckets.put_away {
            out.push(DisplayItem::Chat(i));
        }
    } else {
        if !buckets.runs.is_empty() {
            out.push(DisplayItem::RunsFold(buckets.runs.len()));
            if runs_open {
                for &i in &buckets.runs {
                    out.push(DisplayItem::Chat(i));
                }
            }
        }
        if !buckets.put_away.is_empty() {
            out.push(DisplayItem::PutAwayFold(buckets.put_away.len()));
            if put_away_open {
                for &i in &buckets.put_away {
                    out.push(DisplayItem::Chat(i));
                }
            }
        }
    }
    out
}

/// Format one conversation row for the TUI `Table`:
/// columns = [name, folder (when another one), when, model (with "run" for eva run)]
pub(crate) fn table_row(entry: &Entry, folder: &Path, lanes: &[ConfiguredLane], is_put_away: bool) -> Row {
    let name = clip(&entry.title(), 44);
    let place = if entry.in_folder(folder) {
        String::new()
    } else {
        entry.folder_label().map(|f| clip_start(&f, 24)).unwrap_or_default()
    };
    let when = entry.when_label();
    let mut model = entry.model_label(lanes);
    if entry.is_run() {
        model = if model.is_empty() { "run".into() } else { format!("run · {model}") };
    }
    if is_put_away {
        model = if model.is_empty() { "put away".into() } else { format!("{model} · put away") };
    }
    Row::new(&[&name, &place, &when, &clip(&model, 24)])
}

pub(crate) fn fold_row(item: &DisplayItem, signs: Signs) -> Row {
    let dots = signs.write("…");
    match *item {
        DisplayItem::RunsFold(n) => {
            let label = if n == 1 { format!("1 run {dots}") } else { format!("{n} runs {dots}") };
            Row::new(&[&label, "", "", ""])
        }
        DisplayItem::PutAwayFold(n) => Row::new(&[&format!("Put away ({n})"), "", "", ""]),
        DisplayItem::Chat(_) => Row::new(&["", "", "", ""]),
    }
}

/// What `choose_from` returns: either the chosen conversation, or nothing, plus any last
/// archived entry so the caller (`/resume` in chat) can support `/undo`.
pub(crate) struct Chosen {
    pub(crate) entry: Option<Entry>,
    pub(crate) last_archived: Option<ArchivedUndo>,
}

/// Information needed to undo a Del / `d` archive action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ArchivedUndo {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) file: Option<PathBuf>,
    #[cfg(feature = "full")]
    pub(crate) kind: UndoKind,
}

#[cfg(feature = "full")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UndoKind {
    Local,
    Work,
    Chat { agent: String },
}

/// Put away (archive) or restore an entry on disk / daemon.
pub(crate) fn archive_or_restore(entry: &Entry, archived: bool, now: u64) -> Result<Option<ArchivedUndo>, String> {
    match entry {
        Entry::Local(chat) => {
            if archived
                && chat
                    .file
                    .parent()
                    .is_some_and(|dir| eva_harness::holder(dir, &chat.id).is_some())
            {
                return Err("This chat is open in another terminal. Close it there first.".into());
            }
            chats::set_archived(&chat.file, archived, now).map_err(|e| format!("Could not update chat: {e}"))?;
            Ok(Some(ArchivedUndo {
                id: chat.id.clone(),
                title: local_title(chat),
                file: Some(chat.file.clone()),
                #[cfg(feature = "full")]
                kind: UndoKind::Local,
            }))
        }
        #[cfg(feature = "full")]
        Entry::Work { work, .. } => {
            let api = crate::work_cmd::connect_work_api().map_err(|e| e.user_message())?;
            let path = format!("/api/local/work-sessions/{}/archive", crate::chat::api::encode(&work.id));
            api.post_json(&path, &serde_json::json!({ "archived": archived }))
                .map_err(|e| e.user_message())?;
            Ok(Some(ArchivedUndo {
                id: work.id.clone(),
                title: work.title.clone(),
                file: None,
                kind: UndoKind::Work,
            }))
        }
        #[cfg(feature = "full")]
        Entry::Chat { id, title, agent, .. } => {
            let api = crate::chat::daemon::connect().map_err(|e| e.user_message())?;
            let path = format!(
                "/api/dots/{}/threads/{}",
                crate::chat::api::encode(agent),
                crate::chat::api::encode(id)
            );
            api.call("PATCH", &path, &[], Some(&serde_json::json!({ "archived": archived })))
                .map_err(|e| e.message)?;
            Ok(Some(ArchivedUndo {
                id: id.clone(),
                title: title.clone(),
                file: None,
                kind: UndoKind::Chat { agent: agent.clone() },
            }))
        }
    }
}

/// Restore a previously put-away conversation via `/undo` or `u`.
pub(crate) fn undo_archive(undo: &ArchivedUndo, now: u64) -> Result<(), String> {
    if let Some(file) = &undo.file {
        return chats::set_archived(file, false, now).map_err(|e| format!("Could not restore chat: {e}"));
    }
    #[cfg(feature = "full")]
    match &undo.kind {
        UndoKind::Local => {}
        UndoKind::Work => {
            let api = crate::work_cmd::connect_work_api().map_err(|e| e.user_message())?;
            let path = format!("/api/local/work-sessions/{}/archive", crate::chat::api::encode(&undo.id));
            api.post_json(&path, &serde_json::json!({ "archived": false }))
                .map_err(|e| e.user_message())?;
        }
        UndoKind::Chat { agent } => {
            let api = crate::chat::daemon::connect().map_err(|e| e.user_message())?;
            let path = format!(
                "/api/dots/{}/threads/{}",
                crate::chat::api::encode(agent),
                crate::chat::api::encode(&undo.id)
            );
            api.call("PATCH", &path, &[], Some(&serde_json::json!({ "archived": false })))
                .map_err(|e| e.message)?;
        }
    }
    Ok(())
}

/// A query already resolved to several hits must show each name, including folded chats.
pub(crate) enum Conversations {
    Load,
    All(Vec<Entry>),
    Matches(Vec<Entry>),
}

/// Interactive picker shared by `eva resume` and `/resume`.
pub(crate) fn choose<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    data: &Path,
    folder: &Path,
    find: &str,
    source: Conversations,
) -> io::Result<Chosen> {
    let lanes = models::lanes(data);
    let put_away_after = settings_cmd::put_away_after_in(data);
    let unseen = super::going_on::unseen_finished_ids(data);
    let signs = screen.paint().signs();

    let (send, found) = channel();
    let filling = matches!(source, Conversations::Load);
    let narrowed = matches!(source, Conversations::Matches(_));
    let mut all = match source {
        Conversations::All(entries) | Conversations::Matches(entries) => entries,
        Conversations::Load => {
            let from = data.to_path_buf();
            std::thread::spawn(move || {
                #[cfg(feature = "full")]
                let entries = super::chats::load_all(&from, None);
                #[cfg(not(feature = "full"))]
                let entries = super::chats::merge(chats::all(&from));
                let _ = send.send(entries);
            });
            Vec::new()
        }
    };
    let mut runs_open = false;
    let mut put_away_open = false;
    let mut last_archived: Option<ArchivedUndo> = None;

    let mut table = Table {
        title: "Conversations".into(),
        gives_way: vec![1, 3],
        delete: true,
        undo: false,
        filling,
        find: find.into(),
        empty: "No conversation yet.".into(),
        ..Table::default()
    };

    let rebuild = |all: &[Entry],
                   runs_open: bool,
                   put_away_open: bool,
                   searching: bool,
                   now: u64|
     -> (Vec<DisplayItem>, Vec<Row>) {
        let buckets = bucketize(all, folder, put_away_after, now, &unseen);
        let put_away_set: std::collections::HashSet<usize> = buckets.put_away.iter().copied().collect();
        let items = visible_items(&buckets, runs_open, put_away_open, searching);
        let rows = items
            .iter()
            .map(|item| match *item {
                DisplayItem::Chat(idx) => table_row(&all[idx], folder, &lanes, put_away_set.contains(&idx)),
                _ => fold_row(item, signs),
            })
            .collect();
        (items, rows)
    };

    loop {
        let now = now_secs();
        // When user types a filter query, search across runs and put-away too.
        let mut searching = narrowed || !table.find.trim().is_empty();
        let (mut items, rows) = rebuild(&all, runs_open, put_away_open, searching, now);
        table.rows = rows;
        table.undo = last_archived.is_some();
        table.keys = if last_archived.is_some() {
            "Enter goes on · Del/d puts away · u undoes · Esc closes".into()
        } else {
            "Enter goes on · Del/d puts away · type filters · Esc closes".into()
        };

        let choice = screen.table(&mut table, |table| {
            let loaded = match found.try_recv() {
                Ok(entries) => {
                    all = entries;
                    table.filling = false;
                    true
                }
                Err(TryRecvError::Disconnected) => {
                    table.filling = false;
                    false
                }
                Err(TryRecvError::Empty) => false,
            };
            let expand = narrowed || !table.find.trim().is_empty();
            if loaded || searching != expand {
                searching = expand;
                let (new_items, rows) = rebuild(&all, runs_open, put_away_open, expand, now_secs());
                items = new_items;
                table.refill(rows);
            }
        })?;

        match choice {
            Choice::Made(Took::Row(at, _)) => match items.get(at) {
                Some(DisplayItem::Chat(idx)) => {
                    return Ok(Chosen { entry: all.get(*idx).cloned(), last_archived });
                }
                Some(DisplayItem::RunsFold(_)) => {
                    runs_open = !runs_open;
                }
                Some(DisplayItem::PutAwayFold(_)) => {
                    put_away_open = !put_away_open;
                }
                None => {}
            },
            Choice::Made(Took::Delete(at)) => {
                if let Some(DisplayItem::Chat(idx)) = items.get(at).copied() {
                    if let Some(entry) = all.get(idx).cloned() {
                        match archive_or_restore(&entry, true, now_secs()) {
                            Ok(undo) => {
                                if let Some(u) = undo {
                                    screen.say(
                                        &format!("Put away \"{}\". Press u or /undo to bring it back.", u.title),
                                        Paint::dim,
                                    )?;
                                    last_archived = Some(u);
                                }
                                // Mark locally in `all` so the row moves under Put away immediately.
                                if let Some(slot) = all.get_mut(idx) {
                                    slot.mark_archived_in_memory(true, now_secs());
                                }
                            }
                            Err(why) => screen.say(&why, Paint::bad)?,
                        }
                    }
                }
            }
            Choice::Made(Took::Undo) => {
                if let Some(undo) = last_archived.take() {
                    match undo_archive(&undo, now_secs()) {
                        Ok(()) => {
                            if let Some(slot) = all.iter_mut().find(|e| e.id() == undo.id) {
                                slot.mark_archived_in_memory(false, now_secs());
                            }
                            screen.say(&format!("Brought back \"{}\".", undo.title), Paint::dim)?;
                        }
                        Err(why) => {
                            screen.say(&why, Paint::bad)?;
                            last_archived = Some(undo);
                        }
                    }
                }
            }
            Choice::Made(Took::Tab | Took::Other | Took::Typed) => {}
            Choice::Back | Choice::Interrupt => {
                return Ok(Chosen { entry: None, last_archived });
            }
        }
        if screen.motion() == eva_tui::Motion::Words && all.is_empty() {
            screen.say("No conversation yet.", Paint::dim)?;
            return Ok(Chosen { entry: None, last_archived });
        }
    }
}

// ------------------------------------------------------------------------------------------------
// `eva sessions` table formatting (with short IDs, folder order, folded runs & put away)
// ------------------------------------------------------------------------------------------------

/// Render `eva sessions` for a terminal window of `columns` width.
pub(crate) fn format_sessions_table(
    entries: &[Entry],
    folder: &Path,
    lanes: &[ConfiguredLane],
    put_away_after: PutAwayAfter,
    now: u64,
    unseen_finished: &std::collections::HashSet<String>,
    show_all: bool,
    columns: usize,
    style: &Style,
    signs: Signs,
) -> Vec<String> {
    let buckets = bucketize(entries, folder, put_away_after, now, unseen_finished);
    let all_ids: Vec<&str> = entries.iter().map(Entry::id).collect();
    let short_of = |id: &str| short_id(id, all_ids.iter().copied());
    let dots = signs.write("…");
    let sep = signs.write(" · ");

    let mut rows: Vec<(String, String, String)> = Vec::new();
    let push_entry = |rows: &mut Vec<(String, String, String)>, idx: usize, extra: &str| {
        let e = &entries[idx];
        let sid = short_of(e.id());
        let title = e.title();
        let mut parts: Vec<String> = Vec::new();
        if !e.in_folder(folder) {
            if let Some(f) = e.folder_label() {
                parts.push(f);
            }
        }
        let when = e.when_label();
        if !when.is_empty() {
            parts.push(when);
        }
        let model = e.model_label(lanes);
        if e.is_run() {
            parts.push(if model.is_empty() { "run".into() } else { format!("run{sep}{model}") });
        } else if !model.is_empty() {
            parts.push(model);
        }
        if !extra.is_empty() {
            parts.push(extra.into());
        }
        rows.push((sid, title, parts.join(&sep)));
    };

    for &i in &buckets.main {
        push_entry(&mut rows, i, "");
    }
    if show_all {
        for &i in &buckets.runs {
            push_entry(&mut rows, i, "");
        }
        for &i in &buckets.put_away {
            push_entry(&mut rows, i, "put away");
        }
    }

    let id_w = rows.iter().map(|(id, _, _)| width(id)).max().unwrap_or(4);
    let title_w = rows.iter().map(|(_, t, _)| width(t)).max().unwrap_or(0).min(columns * 2 / 5);
    let detail_room = columns.saturating_sub(id_w + title_w + 5);

    let mut lines = Vec::new();
    for (id, title, detail) in &rows {
        if detail_room < 24 {
            lines.push(clip(title, columns.saturating_sub(1)));
            lines.push(style.dim(&clip(&format!("  {id}{sep}{detail}"), columns.saturating_sub(1))));
        } else {
            lines.push(format!(
                "{}  {}  {}",
                style.accent(&pad(id, id_w)),
                pad(&clip(title, title_w), title_w),
                style.dim(&clip(detail, detail_room)),
            ));
        }
    }

    if !show_all {
        if !buckets.runs.is_empty() {
            let n = buckets.runs.len();
            let label = if n == 1 { format!("1 run {dots}") } else { format!("{n} runs {dots}") };
            lines.push(style.dim(&format!("{label}  (eva sessions --all or eva resume to open)")));
        }
        if !buckets.put_away.is_empty() {
            let n = buckets.put_away.len();
            lines.push(style.dim(&format!("Put away ({n})  (eva sessions --all or eva resume to search)")));
        }
    }

    lines.push(format!(
        "{}  {}{}{}  {}",
        style.accent("eva resume ID"),
        style.dim("go on"),
        style.dim(&sep),
        style.accent("eva resume"),
        style.dim("choose from the list"),
    ));
    lines
}

// ------------------------------------------------------------------------------------------------
// 4. `eva sessions --clean [--older-than 30d]`
// ------------------------------------------------------------------------------------------------

/// One local session eligible for deletion by `eva sessions --clean`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CleanCandidate {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) file: PathBuf,
    pub(crate) used_secs: u64,
    pub(crate) bytes: u64,
    pub(crate) snapshot: chats::LocalSnapshot,
}

fn clean_candidates_from(
    data: &Path,
    all_local: &[eva_harness::Glance],
    older_than_secs: u64,
    now: u64,
    live_ids: &std::collections::HashSet<String>,
) -> Vec<CleanCandidate> {
    let mut out = Vec::new();
    for chat in all_local {
        if !chats::is_safe_id(&chat.id) {
            continue;
        }
        let meta = meta_of(&chat.file);
        let used_secs = (chat.used_ms / 1000).max(meta.restored_at.unwrap_or(0));
        if now.saturating_sub(used_secs) < older_than_secs {
            continue;
        }
        if live_ids.contains(&chat.id) {
            continue;
        }
        if meta.pinned {
            continue;
        }
        if let Some(parent) = chat.file.parent() {
            if eva_harness::holder(parent, &chat.id).is_some() {
                continue;
            }
        }
        let Some(snapshot) = chats::snapshot_local(data, chat) else {
            continue;
        };
        let bytes = chats::local_size(data, &chat.id, &chat.file);
        out.push(CleanCandidate {
            id: chat.id.clone(),
            title: local_title(chat),
            file: chat.file.clone(),
            used_secs,
            bytes,
            snapshot,
        });
    }
    out.sort_by_key(|c| c.used_secs);
    out
}

/// Interactive `eva sessions --clean [--older-than 30d]` implementation, testable with custom I/O,
/// clock, and a live-session loader that is re-queried after confirmation before deletion.
pub(crate) fn run_clean_with(
    data: &Path,
    older_than_arg: Option<&str>,
    now: u64,
    mut load_live_ids: impl FnMut() -> Result<std::collections::HashSet<String>, String>,
    interactive: bool,
    mut input: impl BufRead,
    mut out: impl Write,
) -> Result<usize, String> {
    let age_label = older_than_arg.unwrap_or("30d");
    let age_secs = parse_age_secs(age_label)?;
    let initial_live = load_live_ids()?;
    let all_local = chats::all(data);
    let candidates = clean_candidates_from(data, &all_local, age_secs, now, &initial_live);
    if candidates.is_empty() {
        writeln!(out, "Nothing to delete (older than {age_label}).")
            .map_err(|e| format!("Could not write preview: {e}"))?;
        out.flush().map_err(|e| format!("Could not write preview: {e}"))?;
        return Ok(0);
    }
    let total_bytes: u64 = candidates.iter().fold(0u64, |acc, c| acc.saturating_add(c.bytes));
    let count = candidates.len();
    let preview_word = if count == 1 { "conversation" } else { "conversations" };
    writeln!(
        out,
        "{count} {preview_word} older than {age_label} ({}):",
        format_bytes(total_bytes)
    )
    .map_err(|e| format!("Could not write preview: {e}"))?;

    let all_ids: Vec<&str> = all_local.iter().map(|g| g.id.as_str()).collect();
    for c in &candidates {
        let sid = short_id(&c.id, all_ids.iter().copied());
        let title = eva_tui::clean(&c.title).replace('\n', " ");
        let age = eva_tui::ago(i64::try_from(now.saturating_sub(c.used_secs)).unwrap_or(i64::MAX));
        writeln!(
            out,
            "  {sid}  {}  {}  {}",
            clip(&title, 40),
            age,
            format_bytes(c.bytes)
        )
        .map_err(|e| format!("Could not write preview: {e}"))?;
    }
    if !interactive {
        writeln!(out, "Run in a terminal to confirm deletion.")
            .map_err(|e| format!("Could not write preview: {e}"))?;
        out.flush().map_err(|e| format!("Could not write preview: {e}"))?;
        return Ok(0);
    }
    write!(
        out,
        "Delete {count} {preview_word} and their files ({})? [y/N] ",
        format_bytes(total_bytes)
    )
    .map_err(|e| format!("Could not write confirmation prompt: {e}"))?;
    out.flush().map_err(|e| format!("Could not write confirmation prompt: {e}"))?;

    let mut answer = String::new();
    input.read_line(&mut answer).map_err(|e| format!("Could not read answer: {e}"))?;
    let yes = matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes");
    if !yes {
        let _ = writeln!(out, "Kept everything.");
        return Ok(0);
    }

    // Re-check live/running/awaiting-input state after the user answered before removing anything.
    let live_now = load_live_ids()?;
    let mut deleted = 0usize;
    let mut skipped = 0usize;
    let mut partial = 0usize;
    let mut failed = 0usize;
    let mut freed_bytes = 0u64;
    let mut failure_lines: Vec<String> = Vec::new();

    for c in &candidates {
        let sid = short_id(&c.id, all_ids.iter().copied());
        match chats::delete_local_checked(data, &c.snapshot, age_secs, now, live_now.contains(&c.id)) {
            chats::DeleteOutcome::Deleted { bytes_freed } => {
                deleted += 1;
                freed_bytes = freed_bytes.saturating_add(bytes_freed);
            }
            chats::DeleteOutcome::Skipped { .. } => {
                skipped += 1;
            }
            chats::DeleteOutcome::Failed { deleted_main, bytes_freed, error } => {
                freed_bytes = freed_bytes.saturating_add(bytes_freed);
                if deleted_main {
                    partial += 1;
                    failure_lines.push(format!("  {sid}: partially deleted ({error})"));
                } else {
                    failed += 1;
                    failure_lines.push(format!("  {sid}: kept ({error})"));
                }
            }
        }
    }
    for line in &failure_lines {
        let _ = writeln!(out, "{line}");
    }
    let deleted_word = if deleted == 1 { "conversation" } else { "conversations" };
    let mut notes: Vec<String> = Vec::new();
    if partial > 0 {
        notes.push(format!("{partial} partially deleted"));
    }
    if skipped > 0 {
        notes.push(format!("{skipped} skipped"));
    }
    if failed > 0 {
        notes.push(format!("{failed} failed"));
    }
    if notes.is_empty() {
        let _ = writeln!(
            out,
            "Deleted {deleted} {deleted_word} ({} freed).",
            format_bytes(freed_bytes)
        );
    } else {
        let _ = writeln!(
            out,
            "Deleted {deleted} {deleted_word} ({} freed; {}).",
            format_bytes(freed_bytes),
            notes.join(", ")
        );
    }
    Ok(deleted)
}

/// Interactive `eva sessions --clean [--older-than 30d]` implementation, testable with custom I/O and clock.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn run_clean_with_io(
    data: &Path,
    older_than_arg: Option<&str>,
    now: u64,
    live_ids: &std::collections::HashSet<String>,
    interactive: bool,
    input: impl BufRead,
    out: impl Write,
) -> Result<usize, String> {
    run_clean_with(data, older_than_arg, now, || Ok(live_ids.clone()), interactive, input, out)
}

/// Format a local chat's model name for display.
pub(crate) fn local_model_label(chat: &eva_harness::Glance, lanes: &[ConfiguredLane]) -> String {
    let lane = chat.lane.as_deref().and_then(|id| lanes.iter().find(|lane| lane.id == id));
    chat.model
        .as_deref()
        .map(|model| decode_session_model(model).1)
        .filter(|model| *model != chats::NO_MODEL)
        .map(|model| models::called(lane, model))
        .unwrap_or_default()
}

/// Display folder label for a path (cleaned of Windows `\\?\UNC\` verbatim prefix).
pub(crate) fn clean_short_folder(raw: &str) -> String {
    let clean = chats::clean_folder_str(raw);
    short_folder(Path::new(&clean))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_harness::{Message as Said, Session};

    fn make_session(data: &Path, id: &str, folder: &str, msg: &str, is_run: bool, pinned: bool) -> PathBuf {
        let dir = data.join("work-native");
        let mut s = Session::create_in(&dir, id, folder).unwrap();
        s.use_model("local:demo-30b", Default::default()).unwrap();
        s.append_message(Said::user(msg)).unwrap();
        let file = dir.join(format!("{id}.jsonl"));
        if is_run {
            chats::mark_run(&file).unwrap();
        }
        if pinned {
            chats::set_pinned(&file, true).unwrap();
        }
        file
    }

    #[test]
    fn end_of_chat_and_run_lines_show_short_id_and_commands() {
        let ids = vec!["ws_b1eb123456".into(), "ws_a3be999999".into()];
        let [r1, r2] = end_of_chat_lines(Some("Greeting and first look"), "ws_b1eb123456", &ids, &Style::plain(), Signs::Full);
        assert_eq!(r1, "Greeting and first look · ws_b1eb");
        assert_eq!(r2, "eva resume b1eb  go on · eva resume  all conversations");

        let run = end_of_run_line("ws_a3be999999", &ids, &Style::plain(), Signs::Full);
        assert_eq!(run, "Go on: eva resume a3be · or eva run -c \"…\"");

        let ascii = end_of_run_line("ws_a3be999999", &ids, &Style::plain(), Signs::Ascii);
        assert_eq!(ascii, "Go on: eva resume a3be - or eva run -c \"...\"");
    }

    #[test]
    fn runs_are_folded_and_put_away_uses_fake_clock() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let here = Path::new(r"\\server\share\demo");
        let here_unc = Path::new(r"\\?\UNC\SERVER\share\demo");
        let other = Path::new("/srv/other-repo");

        make_session(data, "ws_aaaa111111", &here.to_string_lossy(), "Chat here", false, false);
        make_session(data, "ws_bbbb222222", &here_unc.to_string_lossy(), "Run here", true, false);
        make_session(data, "ws_cccc333333", &other.to_string_lossy(), "Chat elsewhere", false, false);
        make_session(data, "ws_dddd444444", &here.to_string_lossy(), "Old pinned chat", false, true);

        let mut glances = chats::all(data);
        let now = 1_800_000_000u64;
        let day = 86_400u64;
        for g in &mut glances {
            g.used_ms = match g.id.as_str() {
                "ws_aaaa111111" => (now - 1 * day) * 1000,
                "ws_bbbb222222" => (now - 2 * day) * 1000,
                "ws_cccc333333" => (now - 15 * day) * 1000, // older than 14d -> put away
                "ws_dddd444444" => (now - 30 * day) * 1000, // pinned -> stays!
                _ => now * 1000,
            };
        }
        let entries: Vec<Entry> = glances.into_iter().map(Entry::Local).collect();
        let unseen = std::collections::HashSet::new();
        let buckets = bucketize(&entries, here, PutAwayAfter::default(), now, &unseen);

        // Main has ws_aaaa (1d) and ws_dddd (pinned 30d), both in this folder.
        assert_eq!(buckets.main.len(), 2);
        // Active runs has ws_bbbb (2d, matched via UNC spelling!).
        assert_eq!(buckets.runs.len(), 1);
        assert_eq!(entries[buckets.runs[0]].id(), "ws_bbbb222222");
        // Put away has ws_cccc (15d).
        assert_eq!(buckets.put_away.len(), 1);
        assert_eq!(entries[buckets.put_away[0]].id(), "ws_cccc333333");

        // When not searching, runs & put away are folded at the end.
        let vis = visible_items(&buckets, false, false, false);
        assert!(matches!(vis[2], DisplayItem::RunsFold(1)));
        assert!(matches!(vis[3], DisplayItem::PutAwayFold(1)));

        // When searching, runs & put away appear directly so filter finds them.
        let vis_search = visible_items(&buckets, false, false, true);
        assert_eq!(vis_search.len(), 4);
        assert!(vis_search.iter().all(|v| matches!(v, DisplayItem::Chat(_))));

        // At 3 days, the run moves into put away!
        let buckets_later = bucketize(&entries, here, PutAwayAfter::default(), now + day, &unseen);
        assert!(buckets_later.runs.is_empty());
        assert_eq!(buckets_later.put_away.len(), 2);
    }

    #[test]
    fn clean_asks_once_skips_pinned_and_deletes_on_yes() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let old_file = make_session(data, "ws_old1111111", "/srv/demo", "Old chat", false, false);
        let pin_file = make_session(data, "ws_pin2222222", "/srv/demo", "Pinned chat", false, true);
        let live = std::collections::HashSet::new();
        let future_now = now_secs() + 40 * 86_400;

        // Answering "n" deletes nothing.
        let mut out = Vec::new();
        let deleted = run_clean_with_io(data, Some("30d"), future_now, &live, true, &b"n\n"[..], &mut out).unwrap();
        assert_eq!(deleted, 0);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("1 conversation older than 30d") && text.contains("[y/N]"), "{text}");
        assert!(old_file.exists() && pin_file.exists());

        // Answering "y" deletes old chat and sidecars, keeps pinned chat.
        let mut out = Vec::new();
        let deleted = run_clean_with_io(data, Some("30d"), future_now, &live, true, &b"y\n"[..], &mut out).unwrap();
        assert_eq!(deleted, 1);
        assert!(!old_file.exists(), "old session must be deleted");
        assert!(pin_file.exists(), "pinned session must stay");
    }

    #[test]
    fn ambiguous_matches_show_the_names_even_for_runs_and_put_away_chats() {
        use crossterm::event::KeyCode;
        use eva_tui::testing::{press, Reader};
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let here = Path::new("/srv/demo-repo");
        let old = make_session(data, "ws_abcde1", "/srv/demo-repo", "Earlier budget", false, false);
        chats::set_archived(&old, true, now_secs()).unwrap();
        make_session(data, "ws_abcde2", "/srv/demo-repo", "Latest budget", true, false);
        let entries = chats::all(data).into_iter().map(Entry::Local).collect();
        let (mut screen, paper) = Reader::sit((80, 24), vec![("Enter goes on", vec![press(KeyCode::Esc)])]);
        let picked = choose(&mut screen, data, here, "", Conversations::Matches(entries)).unwrap();
        screen.close().unwrap();
        let shown = paper.text();
        assert!(picked.entry.is_none());
        assert!(shown.contains("Earlier budget") && shown.contains("Latest budget"), "{shown}");
    }

    #[test]
    fn clean_keeps_a_chat_restored_recently_or_during_the_question() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let now = now_secs() + 40 * 86_400;
        let before = make_session(data, "ws_restored1", "/srv/demo", "Recovered early", false, false);
        let after = make_session(data, "ws_restored2", "/srv/demo", "Recovered later", false, false);
        let old = make_session(data, "ws_old333333", "/srv/demo", "No longer in use", false, false);
        chats::set_archived(&before, false, now - 60).unwrap();
        let mut calls = 0;
        let mut out = Vec::new();
        let removed = run_clean_with(data, Some("30d"), now, || {
            calls += 1;
            if calls == 2 {
                chats::set_archived(&after, false, now).unwrap();
            }
            Ok(Default::default())
        }, true, &mut &b"yes\n"[..], &mut out).unwrap();
        assert!(before.exists() && after.exists());
        assert!(!old.exists());
        assert_eq!(removed, 1);
        assert!(!String::from_utf8_lossy(&out).contains("Recovered early"));
    }

    #[test]
    fn picker_folds_runs_deletes_with_d_and_undoes_with_u() {
        use crossterm::event::KeyCode;
        use eva_tui::testing::{key, press, Reader};

        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let here = Path::new("/srv/demo-repo");
        let chat_file = make_session(data, "ws_chat111111", "/srv/demo-repo", "Main conversation", false, false);
        make_session(data, "ws_run2222222", "/srv/demo-repo", "Quick one-off task", true, false);
        let entries: Vec<Entry> = chats::all(data).into_iter().map(Entry::Local).collect();

        let (mut screen, paper) = Reader::sit(
            (80, 24),
            vec![
                ("Main conversation", vec![key('d')]),
                ("Put away", vec![key('u')]),
                ("1 run", vec![press(KeyCode::Down), press(KeyCode::Enter)]),
                ("Quick one-off task", vec![press(KeyCode::Down), press(KeyCode::Enter)]),
            ],
        );
        let picked = choose(&mut screen, data, here, "", Conversations::All(entries)).unwrap();
        screen.close().unwrap();
        let chosen = picked.entry.expect("expected the expanded run to be chosen");
        assert_eq!(chosen.id(), "ws_run2222222");
        assert!(meta_of(&chat_file).archived_at.is_none(), "undo must restore the archived chat");
        assert!(paper.text().contains("1 run"), "{}", paper.text());
    }

    struct FailingWriter {
        fail_after: usize,
        written: usize,
    }

    impl Write for FailingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.written >= self.fail_after {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "preview pipe closed"));
            }
            let room = (self.fail_after - self.written).min(buf.len());
            self.written += room;
            if room < buf.len() {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "preview pipe closed"));
            }
            Ok(room)
        }

        fn flush(&mut self) -> io::Result<()> {
            if self.written >= self.fail_after {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "preview flush failed"))
            } else {
                Ok(())
            }
        }
    }

    struct HookBufRead<F: FnOnce()> {
        hook: Option<F>,
        reply: Vec<u8>,
        pos: usize,
    }

    impl<F: FnOnce()> io::Read for HookBufRead<F> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if let Some(hook) = self.hook.take() {
                hook();
            }
            let remaining = &self.reply[self.pos..];
            let n = remaining.len().min(buf.len());
            buf[..n].copy_from_slice(&remaining[..n]);
            self.pos += n;
            Ok(n)
        }
    }

    impl<F: FnOnce()> BufRead for HookBufRead<F> {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            if let Some(hook) = self.hook.take() {
                hook();
            }
            Ok(&self.reply[self.pos..])
        }

        fn consume(&mut self, amt: usize) {
            self.pos = (self.pos + amt).min(self.reply.len());
        }
    }

    #[test]
    fn clean_noninteractive_failed_preview_and_ambiguous_answers_never_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let file = make_session(data, "ws_keep111111", "/srv/demo", "Important old chat", false, false);
        let live = std::collections::HashSet::new();
        let future_now = now_secs() + 45 * 86_400;

        // 1. Noninteractive never deletes even if stdin holds "y\n".
        let mut out = Vec::new();
        let deleted = run_clean_with_io(data, Some("30d"), future_now, &live, false, &b"y\n"[..], &mut out).unwrap();
        assert_eq!(deleted, 0);
        assert!(file.exists(), "noninteractive must never delete");
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Run in a terminal to confirm deletion."), "{text}");

        // 2. Failed preview never deletes even when interactive and stdin holds "y\n".
        let mut broken = FailingWriter { fail_after: 12, written: 0 };
        let res = run_clean_with_io(data, Some("30d"), future_now, &live, true, &b"y\n"[..], &mut broken);
        assert!(res.is_err(), "failed preview must return Err");
        assert!(file.exists(), "failed preview must never delete");

        // 3. Non-explicit answers and EOF never delete.
        for bad in [&b""[..], &b"\n"[..], &b"no\n"[..], &b"ye\n"[..], &b"yep\n"[..], &b"yes please\n"[..]] {
            let mut out = Vec::new();
            let deleted = run_clean_with_io(data, Some("30d"), future_now, &live, true, bad, &mut out).unwrap();
            assert_eq!(deleted, 0);
            assert!(file.exists(), "non-explicit answer must never delete");
        }
    }

    #[test]
    fn clean_preview_lists_every_candidate_with_short_id_title_age_and_size() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let mut files = Vec::new();
        for i in 0..25usize {
            let id = format!("ws_item{:06}", i);
            let title = format!("Candidate title {i:02}");
            files.push(make_session(data, &id, "/srv/demo", &title, false, false));
        }
        let live = std::collections::HashSet::new();
        let future_now = now_secs() + 45 * 86_400;

        let mut out = Vec::new();
        let deleted = run_clean_with_io(data, Some("30d"), future_now, &live, false, &b""[..], &mut out).unwrap();
        assert_eq!(deleted, 0);
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("more"), "preview must not truncate candidates: {text}");
        for i in 0..25usize {
            assert!(text.contains(&format!("Candidate title {i:02}")), "missing title {i}: {text}");
            assert!(text.contains(&format!("item{:06}", i)), "missing short id {i}: {text}");
        }
        assert!(text.contains("45 days ago"), "preview must show age from clock: {text}");
        assert!(text.contains(" B") || text.contains(" KB"), "preview must show size: {text}");
        assert!(files.iter().all(|f| f.exists()));
    }

    #[test]
    fn clean_keeps_chats_opened_updated_pinned_or_running_during_prompt_and_reports_exact_freed_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let ok_file = make_session(data, "ws_okdelete01", "/srv/demo", "Safe to delete", false, false);
        let open_file = make_session(data, "ws_opened0002", "/srv/demo", "Opened during prompt", false, false);
        let edited_file = make_session(data, "ws_edited0003", "/srv/demo", "Updated during prompt", false, false);
        let pinned_file = make_session(data, "ws_pinned0004", "/srv/demo", "Pinned during prompt", false, false);
        let running_file = make_session(data, "ws_running005", "/srv/demo", "Started running during prompt", false, false);

        let ok_size = chats::local_size(data, "ws_okdelete01", &ok_file);
        let future_now = now_secs() + 45 * 86_400;

        let held_slot: std::cell::RefCell<Option<eva_harness::Held>> = std::cell::RefCell::new(None);
        let data_for_hook = data.to_path_buf();
        let live_calls = std::cell::Cell::new(0usize);

        let reader = HookBufRead {
            hook: Some(|| {
                // Simulate user opening one chat in another terminal, editing another, and pinning a third.
                let held = eva_harness::hold(data_for_hook.join("work-native"), "ws_opened0002", "terminal").unwrap();
                *held_slot.borrow_mut() = Some(held);
                let (mut s, h) = chats::open(&data_for_hook, "ws_edited0003", "terminal").unwrap();
                s.append_message(Said::user("Fresh turn while prompt waited")).unwrap();
                drop((s, h));
                chats::set_pinned(&data_for_hook.join("work-native/ws_pinned0004.jsonl"), true).unwrap();
            }),
            reply: b"yes\n".to_vec(),
            pos: 0,
        };

        let mut out = Vec::new();
        let deleted = run_clean_with(
            data,
            Some("30d"),
            future_now,
            || {
                let n = live_calls.get();
                live_calls.set(n + 1);
                let mut set = std::collections::HashSet::new();
                if n >= 1 {
                    // Daemon started running or awaiting input on ws_running005 while user answered.
                    set.insert("ws_running005".into());
                }
                Ok(set)
            },
            true,
            reader,
            &mut out,
        )
        .unwrap();
        drop(held_slot);

        assert_eq!(deleted, 1);
        assert!(!ok_file.exists(), "unchanged candidate must be deleted");
        assert!(open_file.exists(), "chat opened in another terminal during prompt must stay");
        assert!(edited_file.exists(), "chat updated during prompt must stay");
        assert!(pinned_file.exists(), "chat pinned during prompt must stay");
        assert!(running_file.exists(), "chat that started running/awaiting input during prompt must stay");

        let text = String::from_utf8(out).unwrap();
        let expected_summary = format!("Deleted 1 conversation ({} freed; 4 skipped).", format_bytes(ok_size));
        assert!(text.contains(&expected_summary), "expected `{expected_summary}` in:\n{text}");
    }

    #[cfg(unix)]
    #[test]
    fn clean_partial_failure_with_symlink_reports_accurate_totals_and_never_touches_outside() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let outside = root.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let outside_file = outside.join("secret.txt");
        let big = vec![b'x'; 16_384];
        std::fs::write(&outside_file, &big).unwrap();

        let ok_file = make_session(&data, "ws_good000001", "/srv/demo", "Good old chat", false, false);
        let trap_file = make_session(&data, "ws_trap000002", "/srv/demo", "Symlink trap chat", false, false);
        std::fs::create_dir_all(data.join("model-sessions")).unwrap();
        symlink(&outside, data.join("model-sessions/ws_trap000002")).unwrap();

        let ok_size = chats::local_size(&data, "ws_good000001", &ok_file);
        let trap_size = chats::local_size(&data, "ws_trap000002", &trap_file);
        assert!(trap_size < 4096, "size must exclude 16 KB outside symlink target: {trap_size}");

        let future_now = now_secs() + 45 * 86_400;
        let live = std::collections::HashSet::new();
        let mut out = Vec::new();
        let deleted = run_clean_with_io(&data, Some("30d"), future_now, &live, true, &b"y\n"[..], &mut out).unwrap();

        assert_eq!(deleted, 1);
        assert!(!ok_file.exists());
        assert!(trap_file.exists(), "trap session must not be deleted on symlink failure");
        assert_eq!(std::fs::read(&outside_file).unwrap(), big, "outside file must stay untouched");
        let text = String::from_utf8(out).unwrap();
        let expected_summary = format!("Deleted 1 conversation ({} freed; 1 failed).", format_bytes(ok_size));
        assert!(text.contains(&expected_summary), "expected `{expected_summary}` in:\n{text}");
    }
}

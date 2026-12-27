//! All saved sessions of this user, found without opening their files. That takes a moment even
//! for thousands of them. Only the ones that a page may show are opened afterwards.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::io::sha256_hex;
use crate::paths::{canonicalize_clean, clean, stamp_secs, strip_verbatim_prefix, system_time_parts, under, TITLE_CAP};
use crate::readers::{claude_folders, inside, rollout_uuid, start, Start};
use crate::resume::{resume_spec, typed, ResumeField};
use crate::rows;
use crate::stores::{stores, Env, READABLE_HARNESSES};
use crate::types::{SessionSummary, StoreKind, StoreLocation};
use crate::{is_valid_session_id, SCAN};

pub(crate) struct Saved {
    /// The id of its row in every list.
    pub id: String,
    pub harness: &'static str,
    pub store: Arc<StoreLocation>,
    /// When it was last written, in Unix seconds.
    pub updated: i64,
    place: Place,
}

enum Place {
    File(PathBuf),
    Row(Start),
}

/// The id of a session that is a file of its own.
pub(crate) fn file_id(path: &Path) -> String {
    sha256_hex(strip_verbatim_prefix(&path.to_string_lossy()).as_bytes())
}

/// The id of a session that is a row in a database.
pub(crate) fn row_id(harness: &str, session: &str) -> String {
    sha256_hex(format!("{harness}:{session}").as_bytes())
}

/// The newest first. Two of the same second keep their order. With a folder, a program that sorts
/// its files by folder is asked for that one only.
pub(crate) fn saved(env: &dyn Env, harness: Option<&str>, folder: Option<&str>) -> Vec<Saved> {
    let mut found = Vec::new();
    for name in READABLE_HARNESSES.iter().filter(|name| harness.is_none_or(|h| h.eq_ignore_ascii_case(name))) {
        for store in stores(env, name).into_iter().map(Arc::new) {
            let mut add = |id, updated, place| found.push(Saved { id, harness: name, store: store.clone(), updated, place });
            for (updated, row) in rows::sessions(name, &store.root) {
                add(row_id(name, &row.session), updated, Place::Row(row));
            }
            for path in files(name, &store.root, folder) {
                let written = fs::metadata(&path).ok().filter(|meta| meta.is_file()).and_then(|meta| meta.modified().ok());
                if let Some(at) = written {
                    add(file_id(&path), system_time_parts(at).0, Place::File(path));
                }
            }
        }
    }
    found.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
    let mut seen = HashSet::new();
    found.retain(|one| seen.insert(one.id.clone()));
    found
}

/// The files that can hold a session, as far as their names say.
fn files(harness: &str, root: &Path, folder: Option<&str>) -> Vec<PathBuf> {
    let next = |folders: Vec<PathBuf>| folders.iter().flat_map(|folder| inside(folder)).collect::<Vec<_>>();
    let mut found = match (harness, folder) {
        ("Claude Code", Some(folder)) => return claude_folders(root, folder),
        // A folder for the year, the month and the day.
        ("Codex", _) => next(next(next(inside(root)))),
        ("OMP" | "Pi" | "Claude Code", _) => next(inside(root)),
        _ => Vec::new(),
    };
    found.retain(|path| match harness {
        "Codex" => path.file_name().and_then(|name| rollout_uuid(name.to_str()?)).is_some(),
        _ => path.extension().is_some_and(|e| e == "jsonl"),
    });
    found
}

/// Leaves only the newest [`SCAN`] of each place where a program keeps sessions.
pub(crate) fn newest_of_each(mut all: Vec<Saved>) -> Vec<Saved> {
    let mut counts = HashMap::new();
    all.retain(|one| {
        let count = counts.entry(one.store.root.clone()).or_insert(0);
        *count += 1;
        *count <= SCAN
    });
    all
}

impl Saved {
    /// What it is about. `first` asks also for the first message when the session has a name.
    /// `None` when it is no session of a person, or a link to somewhere else.
    pub fn start(&self, first: bool) -> Option<Start> {
        match &self.place {
            Place::Row(row) => {
                let mut row = row.clone();
                if first || row.title.trim().is_empty() {
                    row.first = rows::first_message(self.harness, &self.store.root, &row.session);
                }
                Some(row)
            }
            Place::File(path) => {
                let base = canonicalize_clean(&self.store.root).ok()?;
                under(path, &base).then(|| start(self.harness, path, first))?
            }
        }
    }

    /// Its row, or `None` when nobody could name it to its program.
    pub fn summary(&self, start: &Start, windows: bool) -> Option<SessionSummary> {
        let valid = is_valid_session_id(&start.session);
        if !valid && resume_spec(self.harness)?.field == ResumeField::Session {
            return None;
        }
        let named = [&start.title, &start.first].map(|text| clean(text, TITLE_CAP));
        let title = named.into_iter().find(|text| !text.is_empty());
        let mut row = SessionSummary {
            id: self.id.clone(),
            harness: self.harness.into(),
            store: self.store.store,
            home: strip_verbatim_prefix(&self.store.home.to_string_lossy()),
            session: if valid { start.session.clone() } else { String::new() },
            title: title.unwrap_or_else(|| format!("{} session", self.harness)),
            date: start.date.clone(),
            updated: stamp_secs(self.updated),
            path: match &self.place {
                Place::File(path) => strip_verbatim_prefix(&path.to_string_lossy()),
                Place::Row(_) => String::new(),
            },
            command: String::new(),
        };
        if row.store == StoreKind::Account {
            row.command = typed(self.harness, &row, windows).unwrap_or_default();
        }
        Some(row)
    }

    /// Whether its program calls it by this id, as far as that is known without opening it.
    pub fn may_be(&self, session: &str) -> bool {
        match &self.place {
            Place::Row(row) => row.session == session,
            Place::File(path) => path.file_name().is_some_and(|name| name.to_string_lossy().contains(session)),
        }
    }
}

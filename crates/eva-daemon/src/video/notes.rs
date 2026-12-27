//! What Eva wrote down about a video: its spoken words and the answers about it, by the hash of the
//! file. The same video is not paid for twice. The notes go with the chats the video was attached
//! to, or when the person forgets them.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Answers kept for one video.
const MOST: usize = 40;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Line {
    /// Seconds from the start of the video.
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Words {
    /// Who wrote them down.
    pub by: String,
    pub lines: Vec<Line>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Answer {
    pub by: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Notes {
    pub words: Option<Words>,
    /// By what was asked. The empty question is the overview.
    pub answers: BTreeMap<String, Answer>,
    /// The attached files with this content. Without one left the notes go too.
    pub files: BTreeSet<String>,
    /// The video was also watched from a project, so a chat that goes takes no notes with it.
    pub project: bool,
}

fn folder(dir: &Path) -> PathBuf {
    dir.join("video-notes")
}

/// Transcripts that were made as files.
pub(crate) fn transcripts(dir: &Path) -> PathBuf {
    dir.join("artifacts").join("transcripts")
}

/// The hash of a file, read piece by piece. `None` when it cannot be read or the person stopped.
pub(crate) fn hash(path: &Path, stop: &dyn Fn() -> bool) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let (mut sum, mut piece) = (Sha256::new(), vec![0; 1 << 20]);
    loop {
        match file.read(&mut piece).ok()? {
            0 => return Some(format!("{:x}", sum.finalize())),
            n => sum.update(&piece[..n]),
        }
        if stop() {
            return None;
        }
    }
}

impl Notes {
    pub(crate) fn load(dir: &Path, hash: &str) -> Self {
        let raw = std::fs::read(folder(dir).join(format!("{hash}.json"))).unwrap_or_default();
        serde_json::from_slice(&raw).unwrap_or_default()
    }

    /// The answer is already there when this fails, so nothing is lost but the saving.
    pub(crate) fn save(&self, dir: &Path, hash: &str) {
        let mut kept = self.clone();
        while kept.answers.len() > MOST {
            let last = kept.answers.keys().next_back().cloned().unwrap_or_default();
            kept.answers.remove(&last);
        }
        let folder = folder(dir);
        let new = folder.join(format!("{hash}.new"));
        let _ = std::fs::create_dir_all(&folder)
            .and_then(|()| std::fs::write(&new, serde_json::to_vec(&kept).unwrap_or_default()))
            .and_then(|()| std::fs::rename(&new, folder.join(format!("{hash}.json"))));
    }
}

fn all(dir: &Path) -> Vec<String> {
    let files = std::fs::read_dir(folder(dir)).into_iter().flatten().flatten();
    files.filter_map(|f| f.file_name().to_str()?.strip_suffix(".json").map(str::to_string)).collect()
}

pub(crate) fn count(dir: &Path) -> usize {
    all(dir).len()
}

fn forget(dir: &Path, hash: &str) {
    let _ = std::fs::remove_file(folder(dir).join(format!("{hash}.json")));
    let _ = std::fs::remove_dir_all(transcripts(dir).join(hash));
}

pub(crate) fn forget_all(dir: &Path) -> usize {
    let all = all(dir);
    all.iter().for_each(|hash| forget(dir, hash));
    all.len()
}

/// Forget the notes about videos that no chat has any more.
pub(crate) fn sweep(dir: &Path, saved: &dyn Fn(&str) -> bool) {
    for hash in all(dir) {
        let notes = Notes::load(dir, &hash);
        if !notes.project && !notes.files.is_empty() && !notes.files.iter().any(|id| saved(id)) {
            forget(dir, &hash);
        }
    }
}

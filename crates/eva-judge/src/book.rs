//! Every answer is kept in `<EVA_HOME>/judge.jsonl`, for the person to look at.
use crate::Answer;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::Path;

const FILE: &str = "judge.jsonl";
const LARGEST: u64 = 1024 * 1024;

pub(crate) fn key(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    format!("{:x}", hash.finalize())
}

/// An answer that cannot be kept still counts. `rules` is what they say without a judge, or "end" for
/// the last answer of a turn.
pub(crate) fn write(data: &Path, conversation: &str, line: &str, rules: &str, (model, answer): &(String, Result<Answer, String>)) {
    let step: String = line.chars().take(500).collect();
    let mut row = json!({"at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true), "conversation": conversation,
        "step": step, "rules": rules, "model": model});
    match answer {
        Ok(answer) => {
            row["probability"] = json!(answer.probability);
            row["ms"] = json!(answer.time.as_millis() as u64);
        }
        Err(why) => row["trouble"] = json!(why),
    }
    let file = data.join(FILE);
    if file.metadata().is_ok_and(|file| file.len() > LARGEST) {
        let _ = std::fs::rename(&file, data.join(format!("{FILE}.old")));
    }
    let mut open = std::fs::OpenOptions::new();
    open.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let _ = open.open(file).and_then(|mut file| file.write_all(format!("{row}\n").as_bytes()));
}

pub(crate) fn last(data: &Path, count: usize) -> Vec<Value> {
    let text = std::fs::read_to_string(data.join(FILE)).unwrap_or_default();
    text.lines().rev().filter_map(|line| serde_json::from_str(line).ok()).take(count).collect()
}

//! Rules shared by the terminal and the running Eva for finding conversations, keeping short IDs,
//! normalizing folder names (including Windows UNC shares), and putting old conversations away.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;

/// Normal conversations are put away after 14 unused days by default.
pub const DEFAULT_CHAT_DAYS: u32 = 14;
/// `eva run` conversations are put away after 3 unused days by default.
pub const DEFAULT_RUN_DAYS: u32 = 3;
/// Minimum characters of a short ID.
pub const MIN_SHORT_ID: usize = 4;

const DAY_SECS: u64 = 86_400;

/// Normalize a folder path string so Windows verbatim prefixes (`\\?\UNC\server\share`,
/// `\\?\C:\dir`) and ordinary spellings (`\\server\share`, `C:\dir`) match the same folder.
pub fn clean_folder_str(raw: &str) -> String {
    // A space at the end of a directory name can distinguish two projects.
    if raw.trim().is_empty() {
        return String::new();
    }
    let cleaned = if let Some(rest) = strip_prefix_ignore_ascii_case(raw, r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = strip_prefix_ignore_ascii_case(raw, "//?/UNC/") {
        format!(r"\\{}", rest.replace('/', r"\"))
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else if let Some(rest) = raw.strip_prefix("//?/") {
        rest.to_string()
    } else {
        raw.to_string()
    };

    if is_windows_style(&cleaned) {
        let mut s = cleaned.replace('/', r"\");
        // Keep drive roots like `C:\` and bare share roots `\\server\share`.
        while s.ends_with('\\') && !is_windows_root(&s) {
            s.pop();
        }
        s
    } else {
        let mut s = cleaned;
        while s.len() > 1 && s.ends_with('/') {
            s.pop();
        }
        s
    }
}

/// Cleaned display string for a path (strips `\\?\UNC\` -> `\\` and `\\?\`).
pub fn clean_folder(path: &Path) -> String {
    clean_folder_str(&path.to_string_lossy())
}

/// Canonical comparison key for a folder path. Resolves symlinks when the path exists on disk,
/// strips Windows `\\?\UNC\` / `\\?\` prefixes, and compares Windows paths case-insensitively.
pub fn folder_key(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    folder_key_str(&resolved.to_string_lossy())
}

/// Comparison key from a folder string without touching the filesystem.
pub fn folder_key_str(raw: &str) -> String {
    let cleaned = clean_folder_str(raw);
    if is_windows_style(&cleaned) || cfg!(windows) {
        cleaned.to_ascii_lowercase()
    } else {
        cleaned
    }
}

/// Whether two folder paths refer to the same folder.
pub fn same_folder(a: &Path, b: &Path) -> bool {
    let a_raw = a.to_string_lossy();
    let b_raw = b.to_string_lossy();
    if a_raw == b_raw {
        return true;
    }
    if folder_key_str(&a_raw) == folder_key_str(&b_raw) {
        return true;
    }
    folder_key(a) == folder_key(b)
}

fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s.is_char_boundary(prefix.len()) && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn is_windows_style(s: &str) -> bool {
    s.starts_with(r"\\")
        || (s.len() >= 3 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' && matches!(s.as_bytes()[2], b'\\' | b'/'))
}

fn is_windows_root(s: &str) -> bool {
    // `C:\`
    if s.len() == 3 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' && s.as_bytes()[2] == b'\\' {
        return true;
    }
    // `\\server\share\` -> allow stripping trailing slash so `\\server\share` is canonical
    false
}

// ------------------------------------------------------------------------------------------------
// Short IDs and resolution
// ------------------------------------------------------------------------------------------------

/// The part of an ID that distinguishes it (without the common `ws_` prefix).
pub fn id_stem(id: &str) -> &str {
    id.strip_prefix("ws_").unwrap_or(id)
}

/// Shortest prefix of `id` (without `ws_` when present), at least 4 characters, that is unique
/// among `all_ids`. Short IDs with fewer than 4 characters stay whole.
pub fn short_id<'a>(id: &str, all_ids: impl IntoIterator<Item = &'a str>) -> String {
    let stem = id_stem(id);
    let chars: Vec<char> = stem.chars().collect();
    if chars.len() < MIN_SHORT_ID {
        return id.to_string();
    }
    let others: Vec<(String, String)> = all_ids
        .into_iter()
        .filter(|other| *other != id)
        .map(|other| (other.to_ascii_lowercase(), id_stem(other).to_ascii_lowercase()))
        .collect();
    for len in MIN_SHORT_ID..=chars.len() {
        let prefix: String = chars[..len].iter().collect();
        let lower = prefix.to_ascii_lowercase();
        let collides = others.iter().any(|(full, ostem)| ostem.starts_with(&lower) || full.starts_with(&lower));
        if !collides {
            return prefix;
        }
    }
    id.to_string()
}

/// Display form of a short ID: `ws_b1eb` for `ws_...` sessions, otherwise the short ID itself.
pub fn display_id(full_id: &str, short: &str) -> String {
    if full_id.starts_with("ws_") && !short.starts_with("ws_") {
        format!("ws_{short}")
    } else {
        short.to_string()
    }
}

/// Outcome of resolving a user query (ID, short prefix, or words of the title) against a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Match {
    One(usize),
    Many(Vec<usize>),
    None,
}

/// Resolve `query` against a slice of conversations:
/// 1. Exact ID or exact stem match (case-insensitive).
/// 2. Prefix match on full ID or stem when `query` has no whitespace and length >= 4 (or `ws_` + >=1).
/// 3. All whitespace-separated words found in the conversation's title (case-insensitive).
pub fn resolve<T>(items: &[T], id_of: impl Fn(&T) -> &str, title_of: impl Fn(&T) -> String, query: &str) -> Match {
    let q = query.trim();
    if q.is_empty() {
        return Match::None;
    }
    let q_lower = q.to_ascii_lowercase();
    let q_stem = q_lower.strip_prefix("ws_").unwrap_or(&q_lower);

    // 1. Exact match on full ID or stem.
    let exact: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            let id = id_of(item);
            id.eq_ignore_ascii_case(q) || id_stem(id).eq_ignore_ascii_case(q)
        })
        .map(|(i, _)| i)
        .collect();
    if exact.len() == 1 {
        return Match::One(exact[0]);
    } else if exact.len() > 1 {
        return Match::Many(exact);
    }

    // 2. Prefix match on ID or stem (when single token and long enough).
    let no_space = !q.chars().any(char::is_whitespace);
    let prefix_ok = no_space && (q_stem.chars().count() >= MIN_SHORT_ID || (q_lower.starts_with("ws_") && q.chars().count() >= MIN_SHORT_ID));
    if prefix_ok {
        let prefix_hits: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                let id = id_of(item).to_ascii_lowercase();
                let stem = id_stem(&id);
                id.starts_with(&q_lower) || (!q_lower.starts_with("ws_") && stem.starts_with(q_stem)) || (q_lower.starts_with("ws_") && id.starts_with(&q_lower))
            })
            .map(|(i, _)| i)
            .collect();
        if prefix_hits.len() == 1 {
            return Match::One(prefix_hits[0]);
        } else if prefix_hits.len() > 1 {
            return Match::Many(prefix_hits);
        }
    }

    // 3. Title word match (all words present in title, case-insensitive).
    let words: Vec<&str> = q_lower.split_whitespace().collect();
    if !words.is_empty() {
        let name_hits: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                let title = title_of(item).to_lowercase();
                words.iter().all(|w| title.contains(w))
            })
            .map(|(i, _)| i)
            .collect();
        if name_hits.len() == 1 {
            return Match::One(name_hits[0]);
        } else if name_hits.len() > 1 {
            return Match::Many(name_hits);
        }
    }

    Match::None
}

// ------------------------------------------------------------------------------------------------
// Sidecar metadata (`<id>.meta`) — 0.27-compatible
// ------------------------------------------------------------------------------------------------

/// Small flags kept beside a local `.jsonl` file in `<id>.meta` so 0.27 readers stay compatible.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatMeta {
    /// `"run"` for `eva run` conversations; empty for ordinary chats.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub origin: String,
    /// Explicitly put away by the person (unix seconds).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<u64>,
    /// Explicitly restored by the person (unix seconds); resets the auto-put-away clock.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restored_at: Option<u64>,
    /// Pinned so it is never put away automatically.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// True when a turn was interrupted because the terminal closed without Ctrl+B.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cut_off_on_close: bool,
    /// Unix seconds when a finished background run was looked at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<u64>,
}

impl ChatMeta {
    pub fn is_run(&self) -> bool {
        self.origin == "run"
    }

    pub fn is_empty(&self) -> bool {
        self.origin.is_empty()
            && self.archived_at.is_none()
            && self.restored_at.is_none()
            && !self.pinned
            && !self.cut_off_on_close
            && self.seen_at.is_none()
    }
}

/// Read `<id>.meta` beside `file`, returning default when missing or unreadable.
pub fn meta_of(file: &Path) -> ChatMeta {
    eva_harness::beside(file, "meta")
        .and_then(|text| serde_json::from_str::<ChatMeta>(&text).ok())
        .unwrap_or_default()
}

/// Write `<id>.meta` beside `file` (or remove it when completely default).
pub fn save_meta(file: &Path, meta: &ChatMeta) -> std::io::Result<()> {
    if meta.is_empty() {
        eva_harness::delete_beside(file, "meta")
    } else {
        let json = serde_json::to_string(meta).map_err(std::io::Error::other)?;
        eva_harness::keep_beside(file, "meta", &json)
    }
}

/// Update `<id>.meta` in place.
pub fn update_meta(file: &Path, change: impl FnOnce(&mut ChatMeta)) -> std::io::Result<ChatMeta> {
    let mut meta = meta_of(file);
    change(&mut meta);
    save_meta(file, &meta)?;
    Ok(meta)
}

pub fn mark_run(file: &Path) -> std::io::Result<()> {
    update_meta(file, |m| m.origin = "run".into()).map(|_| ())
}

pub fn set_archived(file: &Path, archived: bool, now_secs: u64) -> std::io::Result<()> {
    update_meta(file, |m| {
        if archived {
            m.archived_at = Some(now_secs);
        } else {
            m.archived_at = None;
            m.restored_at = Some(now_secs);
        }
    })
    .map(|_| ())
}

pub fn set_pinned(file: &Path, pinned: bool) -> std::io::Result<()> {
    update_meta(file, |m| m.pinned = pinned).map(|_| ())
}

pub fn set_cut_off_on_close(file: &Path, cut_off: bool) -> std::io::Result<()> {
    update_meta(file, |m| m.cut_off_on_close = cut_off).map(|_| ())
}

pub fn mark_seen(file: &Path, now_secs: u64) -> std::io::Result<()> {
    update_meta(file, |m| m.seen_at = Some(now_secs)).map(|_| ())
}

// ------------------------------------------------------------------------------------------------
// Unified "put away" (auto-archive) rule
// ------------------------------------------------------------------------------------------------

/// The `chats.put_away_after` setting: days of inactivity, or `never`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PutAwayAfter {
    Days(u32),
    Never,
}

impl Default for PutAwayAfter {
    fn default() -> Self {
        Self::Days(DEFAULT_CHAT_DAYS)
    }
}

impl fmt::Display for PutAwayAfter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Days(d) => write!(f, "{d} days"),
            Self::Never => f.write_str("never"),
        }
    }
}

impl PutAwayAfter {
    /// Parse a setting value such as `"14"`, `"14d"`, `"30 days"`, or `"never"`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let s = raw.trim().to_ascii_lowercase();
        if s == "never" || s == "off" || s == "none" {
            return Ok(Self::Never);
        }
        let num = s
            .strip_suffix("days")
            .or_else(|| s.strip_suffix("day"))
            .or_else(|| s.strip_suffix('d'))
            .unwrap_or(&s)
            .trim();
        let days: u32 = num
            .parse()
            .map_err(|_| format!("Invalid chats.put_away_after `{raw}`: expected a number of days (for example 14) or \"never\"."))?;
        if days == 0 {
            return Err("chats.put_away_after must be at least 1 day, or \"never\".".into());
        }
        Ok(Self::Days(days))
    }

    /// Canonical value written to `settings.toml`.
    pub fn to_config_value(self) -> String {
        match self {
            Self::Days(d) => d.to_string(),
            Self::Never => "never".into(),
        }
    }
}

/// Facts needed to decide whether a conversation belongs under "Put away".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PutAwayInput {
    /// Last activity time, in unix seconds.
    pub used_secs: u64,
    /// When the user explicitly restored/unarchived this conversation, if ever.
    pub restored_secs: Option<u64>,
    /// True for `eva run` conversations.
    pub is_run: bool,
    /// Pinned by the user.
    pub pinned: bool,
    /// Currently working / live.
    pub active: bool,
    /// Waiting for an approval or answer from the user.
    pub waiting: bool,
    /// Explicitly archived by the user.
    pub explicitly_archived: bool,
    /// Finished in the background and nobody has looked at it yet.
    pub finished_unseen: bool,
}

/// One rule for CLI, daemon, home, and web: decides whether a conversation is put away at `now_secs`.
pub fn should_put_away(input: &PutAwayInput, setting: PutAwayAfter, now_secs: u64) -> bool {
    if input.active || input.waiting {
        return false;
    }
    if input.explicitly_archived {
        return true;
    }
    if input.pinned {
        return false;
    }
    let PutAwayAfter::Days(chat_days) = setting else {
        return false;
    };
    let effective = input.used_secs.max(input.restored_secs.unwrap_or(0));
    let days = if input.is_run && !input.finished_unseen {
        DEFAULT_RUN_DAYS.min(chat_days)
    } else if input.finished_unseen {
        chat_days.max(DEFAULT_CHAT_DAYS)
    } else {
        chat_days
    };
    now_secs.saturating_sub(effective) >= u64::from(days) * DAY_SECS
}

/// Parse an age such as `"30d"`, `"2w"`, `"12h"`, or `"30"` (days) into seconds.
pub fn parse_age_secs(raw: &str) -> Result<u64, String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return Err("Give an age such as 30d, 14d, or 12h.".into());
    }
    let (num_str, mult) = if let Some(n) = s.strip_suffix('w') {
        (n, 7 * DAY_SECS)
    } else if let Some(n) = s.strip_suffix('d') {
        (n, DAY_SECS)
    } else if let Some(n) = s.strip_suffix('h') {
        (n, 3_600)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 60)
    } else {
        (s.as_str(), DAY_SECS)
    };
    let n: u64 = num_str.trim().parse().map_err(|_| format!("Invalid age `{raw}`: use e.g. 30d, 2w, or 12h."))?;
    if n == 0 {
        return Err("Age must be greater than zero.".into());
    }
    n.checked_mul(mult).ok_or_else(|| format!("Age `{raw}` is too large."))
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct SeenBackgroundFile {
    seen: std::collections::BTreeMap<String, u64>,
    backgrounded: std::collections::BTreeMap<String, u64>,
}

/// IDs of backgrounded conversations that have not been opened since they were sent to background.
/// Reads `<data>/terminal/seen-background.json` without following symlinks.
pub fn unseen_finished_ids(data: &Path) -> std::collections::HashSet<String> {
    let terminal = data.join("terminal");
    let Ok(dir_meta) = std::fs::symlink_metadata(&terminal) else {
        return std::collections::HashSet::new();
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.file_type().is_dir() {
        return std::collections::HashSet::new();
    }
    let path = terminal.join("seen-background.json");
    let Ok(file_meta) = std::fs::symlink_metadata(&path) else {
        return std::collections::HashSet::new();
    };
    if file_meta.file_type().is_symlink() || !file_meta.file_type().is_file() {
        return std::collections::HashSet::new();
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        return std::collections::HashSet::new();
    };
    let Ok(state) = serde_json::from_str::<SeenBackgroundFile>(&text) else {
        return std::collections::HashSet::new();
    };
    state
        .backgrounded
        .into_iter()
        .filter(|(id, bg_ms)| {
            if !crate::chats::is_safe_id(id) {
                return false;
            }
            let seen_ms = state.seen.get(id).copied().unwrap_or(0);
            if seen_ms > 0 && seen_ms >= *bg_ms {
                return false;
            }
            if let Some(file) = crate::chats::file_of(data, id) {
                let meta_seen_ms = meta_of(&file).seen_at.unwrap_or(0).saturating_mul(1000);
                if meta_seen_ms > 0 && meta_seen_ms >= *bg_ms {
                    return false;
                }
            }
            true
        })
        .map(|(id, _)| id)
        .collect()
}

/// Plain human-readable byte size (e.g. `420 B`, `18 KB`, `1.4 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * 1024 * 1024;
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{} KB", (bytes + KB / 2) / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unc_and_verbatim_paths_are_the_same_folder() {
        let a = Path::new(r"\\?\UNC\SERVER\share\demo-repo");
        let b = Path::new(r"\\server\share\demo-repo\");
        let c = Path::new(r"\\?\UNC\SERVER\share\other-repo");
        assert_eq!(clean_folder(a), r"\\SERVER\share\demo-repo");
        assert_eq!(clean_folder(b), r"\\server\share\demo-repo");
        assert!(same_folder(a, b));
        assert_eq!(folder_key(a), folder_key(b));
        assert!(!same_folder(a, c));

        let d1 = Path::new(r"\\?\C:\Users\demo\app\");
        let d2 = Path::new(r"c:\users\demo\app");
        assert_eq!(clean_folder(d1), r"C:\Users\demo\app");
        assert!(same_folder(d1, d2));
    }

    #[test]
    fn short_ids_are_at_least_four_and_grow_on_collision() {
        let ids = ["ws_b1eb123456", "ws_b1eb999999", "ws_a3be000001", "11112222-aaaa", "11112222-bbbb"];
        assert_eq!(short_id("ws_a3be000001", ids), "a3be");
        assert_eq!(display_id("ws_a3be000001", "a3be"), "ws_a3be");
        // Colliding 4-char prefixes expand to 5 chars.
        assert_eq!(short_id("ws_b1eb123456", ids), "b1eb1");
        assert_eq!(short_id("ws_b1eb999999", ids), "b1eb9");
        // UUIDs colliding up to 9 chars expand to 10 chars.
        assert_eq!(short_id("11112222-aaaa", ids), "11112222-a");
        assert_eq!(short_id("11112222-bbbb", ids), "11112222-b");
    }

    #[test]
    fn resolve_matches_short_id_collision_and_title_words() {
        let items = vec![
            ("ws_b1eb123456", "Greeting and first look"),
            ("ws_b1eb999999", "Fix database timeout"),
            ("ws_a3be000001", "Greeting from another folder"),
        ];
        let r = |q| resolve(&items, |x| x.0, |x| x.1.to_string(), q);
        assert_eq!(r("a3be"), Match::One(2));
        assert_eq!(r("ws_a3be"), Match::One(2));
        assert_eq!(r("b1eb1"), Match::One(0));
        assert_eq!(r("b1eb"), Match::Many(vec![0, 1]));
        assert_eq!(r("database timeout"), Match::One(1));
        assert_eq!(r("greeting"), Match::Many(vec![0, 2]));
        assert_eq!(r("does not exist"), Match::None);
    }

    #[test]
    fn put_away_at_14_and_3_days_with_fake_clock_and_protections() {
        let day = DAY_SECS;
        let now = 1_800_000_000u64;
        let default = PutAwayAfter::default();

        // Normal chat: stays at 13 days, put away at 14 days.
        let chat_13d = PutAwayInput { used_secs: now - 13 * day, ..Default::default() };
        let chat_14d = PutAwayInput { used_secs: now - 14 * day, ..Default::default() };
        assert!(!should_put_away(&chat_13d, default, now));
        assert!(should_put_away(&chat_14d, default, now));

        // Run: stays at 2 days, put away at 3 days.
        let run_2d = PutAwayInput { used_secs: now - 2 * day, is_run: true, ..Default::default() };
        let run_3d = PutAwayInput { used_secs: now - 3 * day, is_run: true, ..Default::default() };
        assert!(!should_put_away(&run_2d, default, now));
        assert!(should_put_away(&run_3d, default, now));

        // Pinned, active, waiting all stay even after 100 days.
        let old = now - 100 * day;
        assert!(!should_put_away(&PutAwayInput { used_secs: old, pinned: true, ..Default::default() }, default, now));
        assert!(!should_put_away(&PutAwayInput { used_secs: old, active: true, ..Default::default() }, default, now));
        assert!(!should_put_away(&PutAwayInput { used_secs: old, waiting: true, ..Default::default() }, default, now));

        // Finished unseen run waits 14 days before auto put-away.
        let unseen_5d = PutAwayInput { used_secs: now - 5 * day, is_run: true, finished_unseen: true, ..Default::default() };
        let unseen_14d = PutAwayInput { used_secs: now - 14 * day, is_run: true, finished_unseen: true, ..Default::default() };
        assert!(!should_put_away(&unseen_5d, default, now));
        assert!(should_put_away(&unseen_14d, default, now));

        // `never` keeps old chats, still honours explicit archive.
        assert!(!should_put_away(&chat_14d, PutAwayAfter::Never, now));
        let explicit = PutAwayInput { used_secs: now, explicitly_archived: true, ..Default::default() };
        assert!(should_put_away(&explicit, PutAwayAfter::Never, now));
    }

    #[test]
    fn put_away_setting_and_age_parsing() {
        assert_eq!(PutAwayAfter::parse("14").unwrap(), PutAwayAfter::Days(14));
        assert_eq!(PutAwayAfter::parse("30d").unwrap(), PutAwayAfter::Days(30));
        assert_eq!(PutAwayAfter::parse("never").unwrap(), PutAwayAfter::Never);
        assert!(PutAwayAfter::parse("0").is_err());
        assert_eq!(parse_age_secs("30d").unwrap(), 30 * DAY_SECS);
        assert_eq!(parse_age_secs("2w").unwrap(), 14 * DAY_SECS);
        assert_eq!(parse_age_secs("12h").unwrap(), 12 * 3_600);
    }

    #[test]
    fn put_away_overrides_and_unseen_until_opened_and_027_sidecar_compatibility() {
        let day = DAY_SECS;
        let now = 1_800_000_000u64;

        // Configured override to 7d: normal chat puts away at 7d, run at 3d,
        // unseen finished work stays available for 14d (or until opened).
        let seven = PutAwayAfter::Days(7);
        assert!(!should_put_away(&PutAwayInput { used_secs: now - 6 * day, ..Default::default() }, seven, now));
        assert!(should_put_away(&PutAwayInput { used_secs: now - 7 * day, ..Default::default() }, seven, now));
        assert!(should_put_away(&PutAwayInput { used_secs: now - 3 * day, is_run: true, ..Default::default() }, seven, now));
        assert!(!should_put_away(
            &PutAwayInput { used_secs: now - 10 * day, is_run: true, finished_unseen: true, ..Default::default() },
            seven,
            now,
        ));
        assert!(should_put_away(
            &PutAwayInput { used_secs: now - 14 * day, is_run: true, finished_unseen: true, ..Default::default() },
            seven,
            now,
        ));
        // Once opened (finished_unseen = false), a 5-day-old run moves to put away immediately.
        assert!(should_put_away(
            &PutAwayInput { used_secs: now - 5 * day, is_run: true, finished_unseen: false, ..Default::default() },
            PutAwayAfter::default(),
            now,
        ));

        // Restored chat resets its auto-put-away clock from restored_secs.
        assert!(!should_put_away(
            &PutAwayInput { used_secs: now - 30 * day, restored_secs: Some(now - 2 * day), ..Default::default() },
            PutAwayAfter::default(),
            now,
        ));

        // Unseen background tracking handles first background, seen, and re-backgrounded sessions.
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        std::fs::create_dir_all(data.join("terminal")).unwrap();
        std::fs::write(
            data.join("terminal/seen-background.json"),
            r#"{"seen":{"ws_seen":2000,"ws_rebg":2000},"backgrounded":{"ws_unseen":1000,"ws_seen":1000,"ws_rebg":3000,"../bad":1000}}"#,
        )
        .unwrap();
        let unseen = unseen_finished_ids(data);
        assert!(unseen.contains("ws_unseen"));
        assert!(!unseen.contains("ws_seen"));
        assert!(unseen.contains("ws_rebg"));
        assert!(!unseen.contains("../bad"));

        // Sidecar metadata never modifies the .jsonl log (0.27 compatibility).
        let dir = data.join("sessions");
        let mut old = eva_harness::Session::create_in(&dir, "session-legacy-1", "/home/user/demo-repo").unwrap();
        old.use_model("local/demo", Default::default()).unwrap();
        old.append_message(eva_harness::Message::user("Legacy message")).unwrap();
        let file = dir.join("session-legacy-1.jsonl");
        let before = std::fs::read(&file).unwrap();
        set_archived(&file, true, now).unwrap();
        set_pinned(&file, true).unwrap();
        mark_run(&file).unwrap();
        let after = std::fs::read(&file).unwrap();
        assert_eq!(before, after, "sidecar metadata must never alter the .jsonl file");
        assert!(eva_harness::Session::load(&dir, "session-legacy-1").is_ok());
    }
}

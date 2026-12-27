//! One notification, and the hour of quiet that a person can ask for in the menu bar.
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;

/// What the background service hands over on the standard input.
#[derive(Debug, Deserialize, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub text: String,
    #[serde(default)]
    pub link: String,
}

impl Notice {
    pub fn read(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|_| "This is no notification of Eva.".into())
    }

    /// The same thing said again replaces what stands there already.
    pub fn id(&self) -> String {
        let bytes = self.title.bytes().chain([0]).chain(self.link.bytes());
        format!("eva-{:016x}", bytes.fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)))
    }
}

pub const PAUSE: u64 = 3600;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

fn file(data: &Path) -> PathBuf {
    data.join("run").join("notices-paused-until")
}

pub fn pause(data: &Path, now: u64) -> std::io::Result<()> {
    std::fs::create_dir_all(data.join("run"))?;
    std::fs::write(file(data), (now + PAUSE).to_string())
}

pub fn go_on(data: &Path) {
    let _ = std::fs::remove_file(file(data));
}

/// Until when it stays quiet. A time further away than one pause was not written by Eva.
pub fn paused_until(data: &Path, now: u64) -> Option<u64> {
    let until = std::fs::read_to_string(file(data)).ok()?.trim().parse().ok()?;
    (until > now && until <= now + PAUSE).then_some(until)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_ends_after_an_hour() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(paused_until(dir.path(), 1000), None);
        pause(dir.path(), 1000).unwrap();
        assert_eq!(paused_until(dir.path(), 1001), Some(4600));
        assert_eq!(paused_until(dir.path(), 4600), None);
        go_on(dir.path());
        assert_eq!(paused_until(dir.path(), 1001), None);
        std::fs::write(file(dir.path()), "99999999999").unwrap();
        assert_eq!(paused_until(dir.path(), 1001), None);
    }

    #[test]
    fn the_same_thing_keeps_its_place() {
        let read = |title: &str, link: &str| Notice::read(&serde_json::json!({"title": title, "text": "x", "link": link}).to_string()).unwrap().id();
        assert_eq!(read("Eva", "#/a"), read("Eva", "#/a"));
        assert_ne!(read("Eva", "#/a"), read("Eva", "#/b"));
        assert!(Notice::read("--help").is_err());
    }
}

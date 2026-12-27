//! A made-up `codex` for tests. It answers like the app server of a ChatGPT plan and writes down
//! what it was asked.
use super::*;
use std::collections::BTreeMap;

static PROGRAMS: std::sync::Mutex<BTreeMap<PathBuf, PathBuf>> = std::sync::Mutex::new(BTreeMap::new());

pub(super) fn program(db: &EvaDb) -> Option<PathBuf> {
    PROGRAMS.lock().unwrap().get(&db.data_dir()).cloned()
}

#[cfg(unix)]
const CODEX: &str = include_str!("../../../../eva-model-codex/tests/fixtures/codex.sh");

/// Make `account` the one that the usual and every saved sign-in of this installation has.
#[cfg(unix)]
pub(crate) fn install(db: &EvaDb, account: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = db.data_dir().join("made-up-codex");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("codex");
    std::fs::write(&file, CODEX).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(dir.join("account"), account).unwrap();
    PROGRAMS.lock().unwrap().insert(db.data_dir(), file);
    dir
}

/// The model and the level of every question so far.
#[cfg(unix)]
pub(crate) fn asked(dir: &Path) -> Vec<(String, String)> {
    let lines = std::fs::read_to_string(dir.join("asked")).unwrap_or_default();
    // The program may be in the middle of the last line.
    let whole = lines.rfind('\n').map_or("", |end| &lines[..end]);
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    whole.lines().map(|line| {
        let asked: Value = serde_json::from_str(line).unwrap();
        (text(&asked[0]["params"]["model"]), text(&asked[1]["params"]["effort"]))
    }).collect()
}

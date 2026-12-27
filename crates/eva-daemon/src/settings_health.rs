//! Keeps Eva running when `eva.toml` breaks.
//!
//! After a successful start `eva-d` keeps an owner-only copy of the settings it started with.
//! When the settings file cannot be used at the next start, it reads that copy instead, says so
//! in the log, in `/api/health` and in the web interface, and leaves the broken file untouched.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eva_doctor::repair::write_private_file;
use eva_doctor::settings::{emptied_message, last_good_path, was_emptied};
use eva_doctor::SettingsCheck;
use serde::Serialize;

use crate::config::{load_config_from_dir, parse_settings, read_settings, LoadedConfig, SettingsError, SETTINGS_FILE};

/// Load the settings in `data_dir`, or the last ones Eva started with when the file is broken.
/// Fails only when the file is broken and there is no usable copy.
pub(crate) fn load_or_last_good(data_dir: &Path) -> Result<LoadedConfig, SettingsError> {
    let problem = match usable_text(data_dir) {
        Ok(_) => match load_config_from_dir(data_dir, SETTINGS_FILE) {
            Ok(loaded) => return Ok(loaded),
            Err(problem) => problem,
        },
        Err(problem) => problem,
    };
    match load_config_from_dir(data_dir, eva_doctor::LAST_GOOD_SETTINGS_FILE) {
        Ok(mut loaded) if loaded.text.is_some() => {
            loaded.instead_of = Some(problem);
            Ok(loaded)
        }
        _ => Err(problem),
    }
}

/// The variables that hold a key for Google in the settings Eva may start with.
pub(crate) fn google_key_variables(data_dir: &Path) -> Vec<String> {
    let files = [data_dir.join(SETTINGS_FILE), last_good_path(data_dir)];
    let settings = files.iter().filter_map(|path| crate::config::load_config_str(&read_settings(path).ok()??).ok());
    settings.flat_map(|cfg| cfg.google_key_variables().map(str::to_string).collect::<Vec<_>>()).collect()
}

/// The text of `eva.toml` when Eva can start with it, `None` when there is no such file.
pub(crate) fn usable_text(data_dir: &Path) -> Result<Option<String>, SettingsError> {
    let path = data_dir.join(SETTINGS_FILE);
    let Some(text) = read_settings(&path)? else {
        return Ok(None);
    };
    if text.trim().is_empty() {
        let last_good = read_settings(&last_good_path(data_dir)).ok().flatten();
        if was_emptied(last_good.as_deref()) {
            return Err(SettingsError { message: emptied_message(&path), line: None });
        }
    }
    parse_settings(&path, &text)?;
    Ok(Some(text))
}

/// Log lines for a start with the last settings that worked.
pub(crate) fn last_good_notice(data_dir: &Path, problem: &SettingsError) -> String {
    format!(
        "{}\nEva started with the last settings that worked ({}). Your file was not changed.\n\
         To repair it, run: eva doctor settings-file --fix\n\
         Or correct the file by hand and restart Eva.",
        problem.message,
        last_good_path(data_dir).display()
    )
}

/// Keep an owner-only copy of the settings Eva has just started with.
pub(crate) fn remember_working_settings(data_dir: &Path, loaded_text: Option<&str>) {
    let Some(text) = loaded_text.filter(|t| !t.trim().is_empty()) else {
        return;
    };
    let copy = last_good_path(data_dir);
    let earlier = read_settings(&copy).ok().flatten();
    if earlier.as_deref() == Some(text) {
        return;
    }
    if let Some(earlier) = earlier.filter(|earlier| names_a_model(earlier) && !names_a_model(text)) {
        keep_settings_with_models(data_dir, &earlier);
    }
    if let Err(e) = write_private_file(&copy, text) {
        eprintln!("Eva could not keep a copy of the working settings in {}: {e}", copy.display());
    }
}

/// Name of the copy that is left when a new start has no model settings any more.
const WITH_MODELS_FILE: &str = "eva.toml.last-good-with-models";

fn names_a_model(settings: &str) -> bool {
    toml::from_str::<toml::Table>(settings).is_ok_and(|table| table.contains_key("lanes") || table.contains_key("models"))
}

/// Settings that lost every model can be used, but they are often an accident, so the settings
/// before them stay on disk.
fn keep_settings_with_models(data_dir: &Path, earlier: &str) {
    let path = data_dir.join(WITH_MODELS_FILE);
    match write_private_file(&path, earlier) {
        Ok(()) => eprintln!(
            "The settings no longer name a model. Eva kept the settings from before as {}.",
            path.display()
        ),
        Err(e) => eprintln!("Eva could not keep the settings from before in {}: {e}", path.display()),
    }
}

/// After Eva itself changed `eva.toml`: bring the copy along when it matched the file before.
/// A change made by hand since the start is left out, because no start has proved it yet.
pub(crate) fn follow_own_change(data_dir: &Path, before: &str, after: &str) {
    let copy = read_settings(&last_good_path(data_dir)).ok().flatten();
    if copy.as_deref() == Some(before) {
        remember_working_settings(data_dir, Some(after));
    }
}

/// How the settings file and the running settings relate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum SettingsState {
    Ok,
    /// Started with the last settings that worked, and the file is still broken.
    LastGood,
    /// Started normally, and the file broke while Eva was running.
    Broken,
    /// Started with the last settings that worked. The file can be used again, but says
    /// something else than what is running.
    RestartNeeded,
}

/// The settings part of `/api/health`. Anyone who can reach Eva can read it, so it holds no
/// path, no setting and no parser message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct SettingsReport {
    pub state: SettingsState,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
}

/// Compares the settings file on disk with the settings Eva runs on. Shared by every clone.
#[derive(Clone, Debug, Default)]
pub struct SettingsWatch(Arc<Mutex<Running>>);

#[derive(Debug, Default)]
struct Running {
    data_dir: PathBuf,
    text: Option<String>,
    on_last_good: bool,
}

impl SettingsWatch {
    pub(crate) fn started(data_dir: &Path, loaded: &LoadedConfig) -> Self {
        Self(Arc::new(Mutex::new(Running {
            data_dir: data_dir.to_path_buf(),
            text: loaded.text.clone(),
            on_last_good: loaded.instead_of.is_some(),
        })))
    }

    /// Whether Eva runs on the last settings that worked because the file was broken at the start.
    pub(crate) fn on_last_good(&self) -> bool {
        self.0.lock().is_ok_and(|r| r.on_last_good)
    }

    /// Look at the file now. A repair or a correction by hand shows without a restart.
    pub(crate) fn report(&self) -> SettingsReport {
        let ok = SettingsReport { state: SettingsState::Ok, message: String::new() };
        let Ok(mut running) = self.0.lock() else {
            return ok;
        };
        if running.data_dir.as_os_str().is_empty() {
            return ok;
        }
        let on_disk = usable_text(&running.data_dir);
        let (state, message) = match (on_disk, running.on_last_good) {
            (Err(problem), true) => (
                SettingsState::LastGood,
                format!(
                    "Eva could not read her settings file{}. She started with the last settings that worked and did not change your file.",
                    at_line(&problem)
                ),
            ),
            (Err(problem), false) => (
                SettingsState::Broken,
                format!(
                    "The settings file has a problem{}. Eva keeps running with the settings she started with. Repair it before the next restart.",
                    at_line(&problem)
                ),
            ),
            (Ok(text), true) if text == running.text => {
                running.on_last_good = false;
                return ok;
            }
            (Ok(_), true) => (
                SettingsState::RestartNeeded,
                "The settings file can be read again. Restart Eva to use it (eva service restart). Until then she runs with the last settings that worked.".to_string(),
            ),
            (Ok(_), false) => return ok,
        };
        SettingsReport { state, message }
    }
}

fn at_line(problem: &SettingsError) -> String {
    problem.line.map(|n| format!(" (line {n})")).unwrap_or_default()
}

/// The daemon's answer to "can Eva start with this file?", for `eva doctor`.
pub(crate) fn settings_check(path: &Path) -> SettingsCheck {
    match read_settings(path).and_then(|text| text.map_or(Ok(()), |t| parse_settings(path, &t).map(|_| ()))) {
        Ok(()) => SettingsCheck::Usable,
        Err(problem) => SettingsCheck::Refused(problem.message),
    }
}

/// `eva-d check-settings <FILE>`: one JSON line and an exit code. Starts nothing and writes nothing.
pub(crate) fn check_settings_cli(args: &[String]) -> i32 {
    let [path] = args else {
        eprintln!("Usage: eva-d check-settings <FILE>");
        return 2;
    };
    let (ok, message) = match settings_check(Path::new(path)) {
        SettingsCheck::Refused(message) => (false, message),
        SettingsCheck::Usable | SettingsCheck::NotAsked => (true, String::new()),
    };
    println!("{}", serde_json::json!({ "ok": ok, "message": message }));
    i32::from(!ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const GOOD: &str = "owner_name = \"Alex\"\n\n[server]\nbind = \"127.0.0.1:4399\"\n";

    fn folder(settings: Option<&[u8]>, last_good: Option<&str>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        if let Some(bytes) = settings {
            fs::write(dir.path().join(SETTINGS_FILE), bytes).unwrap();
        }
        if let Some(text) = last_good {
            fs::write(last_good_path(dir.path()), text).unwrap();
        }
        dir
    }

    #[test]
    fn a_broken_file_starts_the_last_good_settings_and_stays_untouched() {
        let broken: [(&str, &[u8], Option<usize>); 5] = [
            ("syntax", b"owner_name = \"Sam\"\n[server\n", Some(2)),
            ("wrong type", b"[server]\nbind = 4399\n", Some(2)),
            ("no port", b"[server]\nbind = \"nowhere\"\n", None),
            ("not text", b"owner_name = \"\xff\"\n", None),
            ("emptied", b"\n", None),
        ];
        for (what, bytes, line) in broken {
            let dir = folder(Some(bytes), Some(GOOD));
            let loaded = load_or_last_good(dir.path()).unwrap_or_else(|e| panic!("{what}: {e:?}"));
            assert_eq!(loaded.config.server.bind, "127.0.0.1:4399", "{what}");
            let problem = loaded.instead_of.clone().expect(what);
            assert_eq!(problem.line, line, "{what}: {problem:?}");
            assert_eq!(fs::read(dir.path().join(SETTINGS_FILE)).unwrap(), bytes, "{what}");

            let watch = SettingsWatch::started(dir.path(), &loaded);
            let report = watch.report();
            assert_eq!(report.state, SettingsState::LastGood, "{what}");
            let text = serde_json::to_string(&report).unwrap();
            let folder_name = dir.path().display().to_string();
            assert!(!text.contains("Sam") && !text.contains("nowhere") && !text.contains(&folder_name), "{what}: {text}");
        }
    }

    #[test]
    fn without_a_usable_copy_a_broken_file_still_stops_the_start() {
        for last_good in [None, Some("[also broken\n")] {
            let dir = folder(Some(b"[server\n"), last_good);
            let problem = load_or_last_good(dir.path()).unwrap_err();
            assert!(problem.message.contains("line 1"), "{problem:?}");
        }
        // No file at all means defaults, whatever the copy says.
        let dir = folder(None, Some(GOOD));
        let loaded = load_or_last_good(dir.path()).unwrap();
        assert!(loaded.text.is_none() && loaded.instead_of.is_none());
    }

    #[test]
    fn the_notice_clears_after_a_repair_and_asks_for_a_restart_after_another_change() {
        let dir = folder(Some(b"[server\n"), Some(GOOD));
        let watch = SettingsWatch::started(dir.path(), &load_or_last_good(dir.path()).unwrap());
        assert!(watch.on_last_good());
        let file = dir.path().join(SETTINGS_FILE);

        fs::write(&file, "owner_name = \"Sam\"\n").unwrap();
        let report = watch.report();
        assert_eq!(report.state, SettingsState::RestartNeeded);
        assert!(report.message.contains("Restart Eva"), "{report:?}");

        fs::write(&file, GOOD).unwrap();
        assert_eq!(watch.report().state, SettingsState::Ok);
        assert!(!watch.on_last_good());
        // Eva's own later change of the file is no reason for a restart.
        fs::write(&file, "owner_name = \"Sam\"\n").unwrap();
        assert_eq!(watch.report().state, SettingsState::Ok);
        fs::write(&file, "[server\n").unwrap();
        assert_eq!(watch.report().state, SettingsState::Broken);
    }

    #[test]
    fn the_copy_is_private_and_follows_only_changes_eva_made() {
        let dir = folder(Some(GOOD.as_bytes()), None);
        remember_working_settings(dir.path(), None);
        assert!(!last_good_path(dir.path()).exists());
        remember_working_settings(dir.path(), Some(GOOD));
        let copy = last_good_path(dir.path());
        assert_eq!(fs::read_to_string(&copy).unwrap(), GOOD);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o600);
        }
        follow_own_change(dir.path(), "changed by hand", "new");
        assert_eq!(fs::read_to_string(&copy).unwrap(), GOOD);
        follow_own_change(dir.path(), GOOD, "owner_name = \"Sam\"\n");
        assert_eq!(fs::read_to_string(&copy).unwrap(), "owner_name = \"Sam\"\n");
    }

    #[test]
    fn settings_that_lost_their_models_do_not_erase_the_ones_before() {
        let with_model = "[[lanes]]\nid = \"demo\"\n";
        let dir = folder(None, Some(with_model));
        let kept = dir.path().join(WITH_MODELS_FILE);
        remember_working_settings(dir.path(), Some("[[lanes]]\nid = \"other\"\n"));
        assert!(!kept.exists(), "a changed model is no loss");
        fs::write(last_good_path(dir.path()), with_model).unwrap();
        for text in ["chat_engine = \"pi\"\n", "owner_name = \"Sam\"\n"] {
            remember_working_settings(dir.path(), Some(text));
            assert_eq!(fs::read_to_string(&kept).unwrap(), with_model);
            assert_eq!(fs::read_to_string(last_good_path(dir.path())).unwrap(), text);
        }
    }

    #[test]
    fn every_key_variable_for_google_is_known_before_anything_starts() {
        let lane = |name: &str, more: &str| format!("[[lanes]]\nid = \"{name}\"\nmodel = \"demo\"\n{more}\n");
        let settings = [
            lane("on", "kind = \"vertex\"\napi_key_env = \"DEMO_ON\""),
            lane("off", "kind = \"Vertex\"\nenabled = false\napi_key_env = \"DEMO_OFF\""),
            lane("pointer", "kind = \"vertex\"\napi_key = \"env:DEMO_POINTED\""),
            lane("other", "kind = \"openai\"\nbase_url = \"https://example.com/v1\"\napi_key_env = \"DEMO_OTHER\""),
        ]
        .concat();
        let last_good = lane("before", "kind = \"vertex\"\napi_key_env = \"DEMO_BEFORE\"");
        let dir = folder(Some(settings.as_bytes()), Some(&last_good));
        // A key for another service stays: the agents that use the same service need it.
        assert_eq!(google_key_variables(dir.path()), ["DEMO_ON", "DEMO_OFF", "DEMO_POINTED", "DEMO_BEFORE"]);
        assert!(google_key_variables(folder(Some(b"broken ["), None).path()).is_empty());
    }
}

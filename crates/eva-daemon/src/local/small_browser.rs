//! The small browser for work without a window on a Mac: whether it is needed, and its download
//! after the person's yes. Why a Mac needs it says `eva_plugins::headless`.
use super::{err, owner, plugin_desktop::setup::Jobs, LocalState};
use axum::extract::{rejection::JsonRejection, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use eva_doctor::{Row, Status};
use eva_plugins::headless;
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Said when an agent of this Mac needs a browser and has none.
pub(crate) const NEEDED: &str = headless::NEEDED;

static JOBS: Jobs = Jobs::new("The download ended without an answer. Try again.");

/// The program for an agent's browser without a window.
pub(crate) fn program() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(path) = std::env::var_os("EVA_TEST_BROWSER").filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    headless::program(&crate::config::default_data_dir())
}

/// What this Mac has. Null on every other system, where an ordinary browser does this work.
pub(crate) fn state(home: &Path) -> Value {
    if !cfg!(target_os = "macos") {
        return Value::Null;
    }
    let setup = headless::setup(home);
    if !setup.supported {
        return Value::Null;
    }
    json!({"installed": setup.installed, "megabytes": setup.megabytes, "job": JOBS.now(home)})
}

/// The row under Health on a Mac. Plugins, routines and Eva's browser checks send the person there
/// too, so the button never depends on an agent with a private browser.
pub(crate) fn row(home: &Path) -> Option<Row> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    check(&headless::setup(home), used(home).unwrap_or(false))
}

/// It is a warning only when an agent has a private browser or a file was changed.
fn check(setup: &headless::Setup, used: bool) -> Option<Row> {
    let (well, detail, fix) = setup.health()?;
    let status = match well {
        true => Status::Ok,
        false if used || setup.damaged => Status::Warn,
        false => Status::Skip,
    };
    Some(Row::new(headless::ROW, headless::TITLE, status, detail, fix))
}

fn used(home: &Path) -> Option<bool> {
    let db = Connection::open_with_flags(home.join("eva.db"), OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let sql = "SELECT EXISTS(SELECT 1 FROM agent_settings WHERE archived=0
        AND json_extract(options,'$.screen')='browser' AND json_extract(options,'$.machine')='')";
    db.query_row(sql, [], |row| row.get(0)).ok()
}

/// Another computer's Eva asks over SSH: `eva-d small-browser`, with `get` after the person's yes.
pub(crate) fn answer(get: bool) {
    let home = crate::config::default_data_dir();
    let mut now = state(&home);
    if get && now.is_object() {
        if let Err(problem) = headless::install(&home, &Default::default()) {
            now["job"] = json!({"problem": problem.to_string()});
        } else {
            now = state(&home);
        }
    }
    println!("{now}");
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Input {
    Status {},
    /// The person's yes to the download.
    Get {},
    Cancel {},
}

pub(super) async fn handle(
    State(app): State<LocalState>,
    headers: HeaderMap,
    body: Result<Json<Input>, JsonRejection>,
) -> Response {
    let actor = match owner(&app.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    let Ok(Json(input)) = body else {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Choose status, get or cancel.");
    };
    let Some(db) = app.db else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "unavailable", "Eva's data folder is not available here.");
    };
    let home = db.data_dir();
    match input {
        Input::Get {} if cfg!(target_os = "macos") && !JOBS.running(&home) => {
            db.append_audit(&actor, "small_browser", "download");
            JOBS.start(home.clone(), (), |home, progress| {
                headless::install(home, progress).map_err(|e| e.to_string())?;
                eva_local::default_cache().invalidate_doctor();
                Ok(())
            });
        }
        Input::Cancel {} => JOBS.cancel(&home),
        _ => {}
    }
    match tokio::task::spawn_blocking(move || state(&home)).await {
        Ok(state) => Json(state).into_response(),
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable", "Eva could not look for the browser."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::EvaDb;

    #[test]
    fn health_always_offers_the_small_browser_and_warns_only_where_an_agent_needs_it() {
        let setup = |installed, damaged| headless::Setup { supported: true, installed, damaged, version: "1", megabytes: 101 };
        // No agent has a browser, but a plugin or a browser check can still send the person here.
        let quiet = check(&setup(false, false), false).unwrap();
        assert!(quiet.status == Status::Skip && quiet.fix.contains("101 MB"), "{quiet:?}");
        assert_eq!(check(&setup(false, true), false).unwrap().status, Status::Warn);
        assert_eq!(row(tempfile::tempdir().unwrap().path()).is_some(), cfg!(target_os = "macos"));
        let missing = check(&setup(false, false), true).unwrap();
        assert_eq!((missing.id.as_str(), missing.status), ("small-browser", Status::Warn));
        assert!(missing.fix.contains("101 MB"), "{missing:?}");
        assert!(check(&setup(false, true), true).unwrap().detail.contains("missing or was changed"));
        assert_eq!(check(&setup(true, false), true).unwrap().status, Status::Ok);
        let elsewhere = headless::Setup { supported: false, ..setup(false, false) };
        assert!(check(&elsewhere, true).is_none());
    }

    #[test]
    fn only_a_private_browser_of_this_computer_counts() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(used(dir.path()), None);
        assert!(!dir.path().join("eva.db").exists(), "looking creates nothing");
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        assert_eq!(used(dir.path()), Some(false));
        let save = |options: Value| {
            let c = db.open_conn().unwrap();
            c.execute("DELETE FROM agent_settings", []).unwrap();
            c.execute(
                "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('eva',1,'demo',0,0,?1)",
                [options.to_string()],
            )
            .unwrap();
        };
        for (options, counts) in [
            (json!({"screen": "browser", "machine": ""}), true),
            (json!({"screen": "off", "machine": ""}), false),
            (json!({"screen": "browser", "machine": "gpu-box"}), false),
        ] {
            save(options);
            assert_eq!(used(dir.path()), Some(counts));
        }
    }
}

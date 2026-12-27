//! Explicit, local checks performed by the same OS identity that runs Eva.
//! Never prompt for access by sweeping a home directory on startup.
use super::{same_desktop, AppState, EvaDb};
use crate::{directory::Directory, projects};
use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use cap_std::fs::Dir;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{net::SocketAddr, path::Path};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Check {
    Status {},
    Screen {},
    Read { project: String },
    Write { project: String, confirmed: bool },
}

const UNAVAILABLE: &str = "Select a visible local project without a sandbox.";
const CHANGED: &str =
    "The project folder moved, is linked or cannot be opened. Check the folder in Work.";
const DENIED: &str = "Eva cannot list this folder under the current system account.";

fn folder_check(db: &EvaDb, id: &str, write: bool) -> Result<Value, &'static str> {
    if id.is_empty() || id.len() > 128 {
        return Err(UNAVAILABLE);
    }
    let folder = || {
        projects::get_project(db, id)
            .ok()
            .flatten()
            .filter(|p| p.shown && !p.sandbox_enabled)
            .map(|p| p.folder)
            .ok_or(UNAVAILABLE)
    };
    let path = folder()?;
    let root = Path::new(&path);
    let issue = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::PermissionDenied => DENIED,
        _ => CHANGED,
    };
    let original = || projects::canonical_folder_matches(root).map_err(issue);
    if !original()? {
        return Err(CHANGED);
    }
    let dir = Dir::open_ambient_dir(root, cap_std::ambient_authority()).map_err(issue)?;
    let identity = Directory::from_open(dir.try_clone().map_err(|_| DENIED)?.into_std_file())
        .ok_or(CHANGED)?;
    let unchanged = || {
        if folder()? != path
            || !original()?
            || Directory::try_open(root).map_err(issue)?.key() != identity.key()
        {
            return Err(CHANGED);
        }
        Ok(())
    };
    unchanged()?;
    // Force the OS to perform a directory read. No names or contents leave the process.
    dir.entries()
        .map_err(|_| DENIED)?
        .next()
        .transpose()
        .map_err(|_| DENIED)?;
    let mut created = None;
    let mut problem = None;
    if write {
        unchanged()?;
        // Directory-relative throughout. No path supplied by the page and no existing
        // file can be selected as the destination, even across a rename.
        match cap_tempfile::TempFile::new_anonymous(&dir) {
            Ok(file) => {
                drop(file);
                created = Some(true);
            }
            Err(e) => {
                created = Some(false);
                problem = Some(match e.kind() {
                    std::io::ErrorKind::PermissionDenied => "The operating system denied file creation.",
                    std::io::ErrorKind::ReadOnlyFilesystem => "This location is mounted read-only.",
                    std::io::ErrorKind::StorageFull => "There is no space left on this drive.",
                    _ => "Couldn’t create a temporary file. Check space, mount settings and folder access.",
                });
            }
        }
    }
    unchanged()?;
    Ok(json!({"read":true, "write":created, "problem":problem}))
}

/// What agent screens find on this computer.
fn screens(db: &EvaDb) -> Value {
    let mut data = crate::agent_screen::prerequisites();
    // On a Mac the small browser is the browser. Only the sign-in window needs an ordinary one.
    data["small"] = crate::local::small_browser::state(&db.data_dir());
    data["platform"] = json!(std::env::consts::OS);
    data
}

fn run(db: &EvaDb, check: Check) -> Result<Value, &'static str> {
    match check {
        Check::Screen {} => Ok(screens(db)),
        Check::Status {} => {
            // Fixed program paths and Eva’s own files only. No shell, window,
            // SSH connection, project access or credential lookup here.
            let home = db.data_dir();
            let plugin = eva_plugins::desktop::setup(&home);
            let storage = Dir::open_ambient_dir(&home, cap_std::ambient_authority())
                .and_then(|dir| cap_tempfile::TempFile::new_anonymous(&dir))
                .is_ok();
            let mut data = screens(db);
            data["version"] = json!(env!("CARGO_PKG_VERSION"));
            data["data"] = json!(storage);
            data["ssh"] = json!(which::which("ssh").is_ok());
            data["computer_use"] = json!(plugin);
            data["projects"] =
                json!(visible_projects(db).map_err(|_| "Could not list saved projects.")?);
            Ok(data)
        }
        Check::Read { project } => folder_check(db, &project, false),
        Check::Write {
            project,
            confirmed: true,
        } => folder_check(db, &project, true),
        Check::Write {
            confirmed: false, ..
        } => Err("Confirm the temporary file test first."),
    }
}

fn visible_projects(db: &EvaDb) -> Result<Vec<Value>, String> {
    // Listing ordinary Project objects also probes each directory. macOS
    // must not open unrelated Files & Folders prompts during this check.
    let c = db.open_conn()?;
    let mut statement=c.prepare("SELECT id,name,folder FROM projects WHERE shown=1 AND sandbox_enabled=0 ORDER BY name,id")
        .map_err(|e|e.to_string())?;
    let rows=statement.query_map([], |r| Ok(json!({
        "id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"folder":r.get::<_,String>(2)?
    }))).map_err(|e|e.to_string())?;
    rows.collect::<Result<Vec<Value>, _>>()
        .map_err(|e| e.to_string())
}

pub(crate) async fn handle(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: Result<Json<Check>, JsonRejection>,
) -> Response {
    if let Err(e) = crate::check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    if !same_desktop(peer, &headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"Check permissions directly on the computer running Eva."})),
        )
            .into_response();
    }
    let Ok(Json(body)) = body else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Choose a device check."})),
        )
            .into_response();
    };
    match tokio::task::spawn_blocking(move || run(&st.db, body)).await {
        Ok(Ok(value)) => ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response(),
        Ok(Err(message)) => (StatusCode::CONFLICT, Json(json!({"error":message}))).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn distinguishes_no_write_from_no_read_and_recovers_after_permission_change() {
        use std::{
            fs,
            os::unix::fs::{MetadataExt, PermissionsExt},
        };
        let home = tempfile::tempdir().unwrap();
        // Privileged container users can write through ordinary mode bits.
        if fs::metadata(home.path()).unwrap().uid() == 0 {
            return;
        }
        let db = EvaDb::open(home.path().join("eva.db")).unwrap();
        let root = home.path().join("restricted");
        fs::create_dir(&root).unwrap();
        let root = projects::canonicalize_clean(root).unwrap();
        let projects::AddOutcome::Added(p) =
            projects::add_project(&db, &root, Some("demo")).unwrap()
        else {
            panic!("missing project")
        };
        let set = |mode| fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
        set(0o500);
        let write = folder_check(&db, &p.id, true);
        set(0o100);
        let read = folder_check(&db, &p.id, false);
        set(0o700);
        let write = write.unwrap();
        assert_eq!(write["read"], true);
        assert_eq!(write["write"], false);
        assert!(write["problem"].as_str().unwrap().contains("denied"));
        assert_eq!(read, Err(DENIED));
        assert_eq!(folder_check(&db, &p.id, true).unwrap()["write"], true);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn permission_checks_stay_local_explicit_and_leave_no_test_files() {
        let home = tempfile::tempdir().unwrap();
        let db = EvaDb::open(home.path().join("eva.db")).unwrap();
        let root = home.path().join("demo");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("keep.txt"), "saved text").unwrap();
        let root = projects::canonicalize_clean(root).unwrap();
        let projects::AddOutcome::Added(project) =
            projects::add_project(&db, &root, Some("demo")).unwrap()
        else {
            panic!("no project")
        };
        let id = project.id;
        let info = run(&db, Check::Status {}).unwrap();
        assert_eq!(info["data"], true);
        assert!(info["browser"].is_boolean());
        let small = &info["small"];
        assert_eq!(small.is_object(), cfg!(target_os = "macos"));
        assert!(small.is_null() || small["installed"] == false && small["megabytes"].as_u64() > Some(90), "{small}");
        assert_eq!(info["platform"], std::env::consts::OS);
        assert_eq!(info["projects"][0]["id"], id);
        assert!(run(&db, Check::Screen {})
            .unwrap()
            .get("projects")
            .is_none());
        let read = run(
            &db,
            Check::Read {
                project: id.clone(),
            },
        )
        .unwrap();
        assert_eq!(read["read"], true);
        assert_eq!(read["write"], Value::Null);
        let write = |confirmed| {
            run(
                &db,
                Check::Write {
                    project: id.clone(),
                    confirmed,
                },
            )
        };
        assert!(write(false).is_err());
        assert_eq!(write(true).unwrap()["write"], true);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        assert_eq!(
            std::fs::read_to_string(root.join("keep.txt")).unwrap(),
            "saved text"
        );
        for bad in [
            json!({"op":"status","command":"other"}),
            json!({"op":"write","project":id}),
            json!({"op":"read","project":id,"path":"/"}),
        ] {
            assert!(serde_json::from_value::<Check>(bad).is_err());
        }
        assert!(folder_check(&db, &root.to_string_lossy(), true).is_err());
        projects::update_project_with_sandbox(&db, &id, None, None, Some(true)).unwrap();
        assert!(visible_projects(&db).unwrap().is_empty());
        assert!(write(true).is_err());
        projects::update_project_with_sandbox(&db, &id, None, Some(false), Some(false)).unwrap();
        assert!(write(true).is_err());
    }
}

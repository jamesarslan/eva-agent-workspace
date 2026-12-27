//! A read-only view for the local owner. This is not a model tool. A request
//! selects a registered project, or one of its Work sessions, and individual
//! child names, never a host path.
//! Re-open each component relative to a held directory without following links.
use super::{
    same_desktop, AppState, ConnectInfo, Extension, HeaderMap, IntoResponse, Json, JsonRejection,
    Response, State, StatusCode,
};
use crate::git_read::git;
use crate::work_sessions::work_copy;
use crate::{db::EvaDb, directory::Directory, job_files, projects, runs, work_policy};
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read;
use std::net::SocketAddr;
use std::path::Path;

const MAX_ITEMS: usize = 400;
const MAX_CHECKED: usize = 16000;
const TEXT_LIMIT: u64 = 256 * 1024;
const IMAGE_LIMIT: u64 = 2 * 1024 * 1024;
const NO_PROJECT: &str = "Choose a local project outside a sandbox.";
const UNAVAILABLE: &str = "This item is missing, private or unavailable. Refresh the folder.";
const NO_PREVIEW: &str =
    "Preview supports UTF-8 text up to 256 KB and PNG, JPEG or WebP images up to 2 MB.";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Query {
    project: String,
    /// A Work session of this project. It can work in its own copy of the folder.
    #[serde(default)]
    session: Option<String>,
    /// Ask Git what changed since the last commit, instead of listing the folder.
    #[serde(default)]
    changes: bool,
    #[serde(default)]
    path: Vec<String>,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    filter: String,
}

fn allowed(name: &str, private: &[String]) -> bool {
    if name.is_empty()
        || name.len() > 255
        || name.starts_with('.')
        || name.ends_with('.')
        || name.trim() != name
        || name.contains(['/', '\\', ':', '~'])
        || name.contains(char::is_control)
        || name.contains([
            '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}',
            '\u{2068}', '\u{2069}',
        ])
        || job_files::looks_like_secret_name(name)
        || work_policy::is_secret_path(name)
        || runs::is_private_folder(name, private)
    {
        return false;
    }
    let lower = name.to_lowercase();
    let stem = lower.split('.').next().unwrap_or("").trim_end();
    !matches!(
        stem,
        "con"
            | "aux"
            | "prn"
            | "nul"
            | "conin$"
            | "conout$"
            | "id_rsa"
            | "id_ed25519"
            | "auth"
            | "login"
            | "keychain"
            | "cookies"
            | "passwords"
            | "token"
            | "tokens"
            | "secrets"
            | "application_default_credentials"
    ) && !((stem.starts_with("com") || stem.starts_with("lpt")) && stem.chars().count() == 4)
        && ![
            ".env",
            ".kdbx",
            ".jks",
            ".keystore",
            ".sqlite",
            ".sqlite3",
            ".db",
            ".pfx",
            ".ppk",
        ]
        .iter()
        .any(|e| lower.ends_with(e))
}

fn regular(meta: &cap_std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use cap_fs_ext::OsMetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM,
        };
        if meta.file_attributes()
            & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_SYSTEM)
            != 0
        {
            return false;
        }
    }
    !meta.is_symlink() && (meta.is_file() || meta.is_dir())
}

fn listing(dir: &Dir, filter: &str, private: &[String]) -> Result<Value> {
    let filter = filter.to_lowercase();
    let mut list = Vec::new();
    let mut more = false;
    for (index, entry) in dir.entries().map_err(|_| UNAVAILABLE)?.enumerate() {
        if index >= MAX_CHECKED {
            more = true;
            break;
        }
        let Ok(entry) = entry else { continue };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !allowed(&name, private) || !name.to_lowercase().contains(&filter) {
            continue;
        }
        let Ok(meta) = dir.symlink_metadata(&name) else {
            continue;
        };
        if !regular(&meta) {
            continue;
        }
        if list.len() >= MAX_ITEMS {
            more = true;
            break;
        }
        list.push((!meta.is_dir(), name.to_lowercase(), name, meta.len()));
    }
    list.sort_unstable();
    let entries: Vec<Value> = list
        .into_iter()
        .map(|(file, _, name, size)| {
            json!({
                "name":name,"folder":!file,"bytes":if file{size}else{0}
            })
        })
        .collect();
    Ok(json!({"entries":entries,"more":more}))
}

fn preview(db: &EvaDb, dir: &Dir, name: &str) -> Result<Value> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let before = dir.symlink_metadata(name).map_err(|_| UNAVAILABLE)?;
    if !regular(&before) || !before.is_file() {
        return Err(UNAVAILABLE);
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = dir.open_with(name, &options).map_err(|_| UNAVAILABLE)?;
    let meta = file.metadata().map_err(|_| UNAVAILABLE)?;
    if !regular(&meta) || !meta.is_file() || meta.nlink() != 1 {
        return Err(UNAVAILABLE);
    }
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let limit = match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" => IMAGE_LIMIT,
        _ => TEXT_LIMIT,
    };
    if meta.len() > limit {
        return Err(NO_PREVIEW);
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UNAVAILABLE)?;
    if bytes.len() as u64 > limit {
        return Err(NO_PREVIEW);
    }
    let mime = match ext.as_str() {
        "png" if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => "image/png",
        "jpg" | "jpeg" if bytes.starts_with(&[255, 216, 255]) => "image/jpeg",
        "webp" if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") => "image/webp",
        _ => "",
    };
    if !mime.is_empty() {
        return Ok(
            json!({"image":format!("data:{mime};base64,{}",STANDARD.encode(&bytes)),"bytes":bytes.len()}),
        );
    }
    if bytes.len() as u64 > TEXT_LIMIT || bytes.contains(&0) {
        return Err(NO_PREVIEW);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| NO_PREVIEW)?;
    if db.secrets_vault.unsafe_for_memory(text) || job_files::text_holds_secret(&bytes) {
        return Err("The file may contain a secret. Open it directly in your local editor.");
    }
    Ok(json!({"text":text,"bytes":bytes.len()}))
}

/// The folder a session of this project works in: the project folder or the session's own copy.
fn session_folder(db: &EvaDb, id: &str, project: &str, folder: String) -> Result<String> {
    let session = crate::work_sessions::db_get_session(db, id)
        .ok()
        .flatten()
        .filter(|s| s.project_id.as_deref() == Some(project) && !s.sandbox_enabled)
        .ok_or(NO_PROJECT)?;
    if session.cwd == folder {
        return Ok(folder);
    }
    let copy = work_copy::own_folder(&db.data_dir(), &session).ok_or(NO_PROJECT)?;
    if !copy.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err("This session's work copy is no longer on this computer.");
    }
    let copy = projects::canonicalize_clean(copy).map_err(|_| NO_PROJECT)?;
    Ok(copy.to_string_lossy().into_owned())
}

/// What Git calls a change, in one word.
fn change_word(code: &str) -> &'static str {
    match code {
        "??" => "New",
        c if c.contains('U') || matches!(c, "AA" | "DD") => "Conflict",
        c if c.contains('D') => "Deleted",
        c if c.contains('A') => "New",
        c if c.contains(['R', 'C']) => "Renamed",
        _ => "Changed",
    }
}

const NO_GIT: &str = "Git does not track this folder, so there is no list of changes.";

/// The files that differ from the last commit. Private names are counted, not named.
fn changed_files(root: &Path, private: &[String]) -> Result<Value> {
    let prefix = git(root, &["rev-parse", "--show-prefix"]).map_err(|_| NO_GIT)?;
    let status = git(root, &["status", "--porcelain=v1", "-z", "--", "."]).map_err(|_| NO_GIT)?;
    let (mut files, mut hidden, mut more) = (Vec::new(), 0, false);
    let mut entries = status.split('\0').filter(|e| e.len() > 3);
    while let Some(entry) = entries.next() {
        let (Some(code), Some(name)) = (entry.get(..2), entry.get(3..)) else { continue };
        if code.contains(['R', 'C']) {
            // The old name follows a renamed file.
            entries.next();
        }
        let name = name.strip_prefix(prefix.trim_end_matches(['\n', '\r'])).unwrap_or(name);
        let path: Vec<&str> = name.trim_end_matches('/').split('/').collect();
        if !path.iter().all(|part| allowed(part, private)) {
            hidden += 1;
        } else if files.len() >= MAX_ITEMS {
            more = true;
        } else {
            files.push(json!({"path":path,"change":change_word(code),"folder":name.ends_with('/')}));
        }
    }
    Ok(json!({"files":files,"hidden":hidden,"more":more}))
}

/// How one file differs from the last commit.
fn file_change(db: &EvaDb, root: &Path, path: &[String], file: &str) -> Result<Value> {
    let name = path.iter().map(String::as_str).chain([file]).collect::<Vec<_>>().join("/");
    let args = ["--literal-pathspecs", "diff", "--no-ext-diff", "--no-textconv", "--no-color", "HEAD", "--", &name];
    let text = git(root, &args).map_err(|_| "Git has no earlier version of this file to compare with.")?;
    if text.len() as u64 > TEXT_LIMIT {
        return Err("This change is too long to show here. Open it with your own Git tool.");
    }
    if db.secrets_vault.unsafe_for_memory(&text) || job_files::text_holds_secret(text.as_bytes()) {
        return Err("The change may contain a secret. Open it directly in your local editor.");
    }
    Ok(json!({"diff":text}))
}

fn inspect(db: &EvaDb, q: &Query, private: &[String]) -> Result<Value> {
    if q.project.is_empty()
        || q.project.len() > 128
        || q.path.len() > 32
        || q.filter.len() > 256
        || q.path
            .iter()
            .chain(q.file.iter())
            .any(|name| !allowed(name, private))
    {
        return Err(UNAVAILABLE);
    }
    let folder = || {
        projects::get_project(db, &q.project)
            .ok()
            .flatten()
            .filter(|p| p.shown && !p.sandbox_enabled)
            .map(|p| p.folder)
            .ok_or(NO_PROJECT)
            .and_then(|folder| match &q.session {
                Some(id) => session_folder(db, id, &q.project, folder),
                None => Ok(folder),
            })
    };
    let path = folder()?;
    let root = Path::new(&path);
    if !projects::is_canonical_folder(root) {
        return Err(NO_PROJECT);
    }
    let mut dir =
        Dir::open_ambient_dir(root, cap_std::ambient_authority()).map_err(|_| NO_PROJECT)?;
    let identity = Directory::from_open(dir.try_clone().map_err(|_| NO_PROJECT)?.into_std_file())
        .ok_or(NO_PROJECT)?;
    if !identity.matches(root) || !projects::is_canonical_folder(root) {
        return Err(NO_PROJECT);
    }
    if q.changes {
        let data = match &q.file {
            Some(name) => file_change(db, root, &q.path, name)?,
            None => changed_files(root, private)?,
        };
        return if path == folder()? && identity.matches(root) { Ok(data) } else { Err(NO_PROJECT) };
    }
    for component in &q.path {
        let meta = dir.symlink_metadata(component).map_err(|_| UNAVAILABLE)?;
        if !meta.is_dir() || !regular(&meta) {
            return Err(UNAVAILABLE);
        }
        dir = dir.open_dir_nofollow(component).map_err(|_| UNAVAILABLE)?;
    }
    let data = match &q.file {
        Some(name) => preview(db, &dir, name)?,
        None => listing(&dir, &q.filter, private)?,
    };
    if path != folder()? || !identity.matches(root) || !projects::is_canonical_folder(root) {
        return Err(NO_PROJECT);
    }
    Ok(data)
}

pub(crate) async fn handle(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: std::result::Result<Json<Query>, JsonRejection>,
) -> Response {
    if let Err(e) = crate::check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    if !same_desktop(peer, &headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"Open project files on the computer running Eva."})),
        )
            .into_response();
    }
    let Ok(Json(query)) = body else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match tokio::task::spawn_blocking(move || inspect(&st.db, &query, &st.cfg.runs.private_folders))
        .await
    {
        Ok(Ok(data)) => (
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Json(data),
        )
            .into_response(),
        Ok(Err(message)) => (StatusCode::FORBIDDEN, Json(json!({"error":message}))).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn file_review_stays_in_one_visible_local_project_and_skips_links_and_secrets() {
        let base = tempfile::tempdir().unwrap();
        let db = EvaDb::open(base.path().join("eva.db")).unwrap();
        let root = base.path().join("project");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src").join("main.rs"), "fn main() {}\n").unwrap();
        let root = projects::canonicalize_clean(root).unwrap();
        let c = db.open_conn().unwrap();
        c.execute(
            "INSERT INTO projects(id,name,folder,shown,sandbox_enabled,created_at)
            VALUES('p_1','Project',?1,1,0,'now')",
            [root.to_str().unwrap()],
        )
        .unwrap();
        let get = |path: Vec<&str>, file: Option<&str>| {
            inspect(
                &db,
                &Query {
                    project: "p_1".into(),
                    session: None,
                    changes: false,
                    path: path.into_iter().map(String::from).collect(),
                    file: file.map(String::from),
                    filter: String::new(),
                },
                &crate::config::default_private_folders(),
            )
        };
        fs::write(root.join(".env"), "hidden").unwrap();
        fs::write(root.join("auth.json"), "account").unwrap();
        fs::create_dir(root.join("Backup")).unwrap();
        fs::write(root.join("Notes.txt"), "Hello π").unwrap();
        let rows = get(vec![], None).unwrap();
        assert_eq!(rows["entries"].as_array().unwrap().len(), 2);
        assert_eq!(rows["entries"][0]["name"], "src");
        assert_eq!(
            get(vec!["src"], Some("main.rs")).unwrap()["text"],
            "fn main() {}\n"
        );
        assert_eq!(get(vec![], Some("Notes.txt")).unwrap()["text"], "Hello π");
        for name in [
            ".env",
            "auth.json",
            "CON.txt",
            "../data",
            "C:\\file",
            "a:b",
            "bad.",
            "folder/file",
            "NUL",
            "..",
            "PROGRA~1",
            "id_rsa",
            "data.env",
        ] {
            assert!(!allowed(name, &[]));
        }
        assert!(get(vec!["Backup"], None).is_err());
        assert!(get(vec![".."], None).is_err());
        assert!(get(vec![], Some(".env")).is_err());
        fs::write(root.join("big.txt"), vec![b'a'; TEXT_LIMIT as usize + 1]).unwrap();
        assert!(get(vec![], Some("big.txt")).is_err());
        fs::write(root.join("data.txt"), "binary\0").unwrap();
        assert!(get(vec![], Some("data.txt")).is_err());
        fs::write(root.join("tokens.txt"), "private").unwrap();
        assert!(get(vec![], Some("tokens.txt")).is_err());
        fs::write(root.join("note.md"), "Do not show :L$$").unwrap();
        assert!(get(vec![], Some("note.md")).is_err());
        let target = base.path().join("outside.txt");
        fs::write(&target, "outside").unwrap();
        fs::hard_link(&target, root.join("copy.txt")).unwrap();
        assert!(get(vec![], Some("copy.txt")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.path(), root.join("alias")).unwrap();
            std::os::unix::fs::symlink(&target, root.join("other.txt")).unwrap();
            assert!(get(vec!["alias"], Some("outside.txt")).is_err());
            assert!(get(vec![], Some("other.txt")).is_err());
        }
        c.execute("UPDATE projects SET sandbox_enabled=1", [])
            .unwrap();
        assert!(get(vec![], None).is_err());
        c.execute("UPDATE projects SET sandbox_enabled=0,shown=0", [])
            .unwrap();
        assert!(get(vec![], Some("Notes.txt")).is_err());
    }

    #[test]
    fn a_session_shows_its_own_work_copy_and_what_git_says_changed() {
        let base = tempfile::tempdir().unwrap();
        let db = EvaDb::open(base.path().join("eva.db")).unwrap();
        let root = base.path().join("project");
        let copy = db.data_dir().join("worktrees").join("ws_copy");
        for folder in [&root, &copy] {
            fs::create_dir_all(folder.join("src")).unwrap();
            fs::write(folder.join("src").join("a.txt"), "one\n").unwrap();
            for args in [
                &["init", "-q"][..],
                &["add", "."],
                &["-c", "user.name=Demo", "-c", "user.email=demo@example.com", "commit", "-qm", "First"],
            ] {
                git(folder, args).unwrap();
            }
        }
        fs::write(copy.join("src").join("a.txt"), "two\n").unwrap();
        fs::write(copy.join("new.txt"), "hello\n").unwrap();
        fs::write(copy.join(".env"), "hidden").unwrap();
        let folder = projects::canonicalize_clean(root).unwrap();
        let folder = folder.to_str().unwrap();
        let c = db.open_conn().unwrap();
        c.execute_batch(&format!(
            "INSERT INTO projects(id,name,folder,shown,sandbox_enabled,created_at) VALUES('p_1','Project','{folder}',1,0,'now');"
        ))
        .unwrap();
        for (id, cwd, tree, project, sandbox) in [
            ("ws_copy", copy.to_str().unwrap(), 1, "p_1", 0),
            ("ws_main", folder, 0, "p_1", 0),
            ("ws_boxed", folder, 0, "p_1", 1),
            ("ws_other", folder, 0, "p_2", 0),
            ("ws_moved", base.path().to_str().unwrap(), 0, "p_1", 0),
        ] {
            c.execute(
                "INSERT INTO work_sessions (id, project_id, project_name, cwd, harness, preset, trust_mode, advisor, worktree, sandbox_enabled, sandbox_backend, status, title, created_at, updated_at)
                 VALUES (?1, ?4, 'Project', ?2, 'eva', '', 'strict', 0, ?3, ?5, '', 'idle', '', 'now', 'now')",
                rusqlite::params![id, cwd, tree, project, sandbox],
            )
            .unwrap();
        }
        let ask = |session: &str, changes: bool, path: &[&str], file: Option<&str>| {
            let query = Query {
                project: "p_1".into(),
                session: Some(session.into()),
                changes,
                path: path.iter().map(|p| p.to_string()).collect(),
                file: file.map(String::from),
                filter: String::new(),
            };
            inspect(&db, &query, &crate::config::default_private_folders())
        };
        assert_eq!(ask("ws_copy", false, &["src"], Some("a.txt")).unwrap()["text"], "two\n");
        assert_eq!(ask("ws_main", false, &["src"], Some("a.txt")).unwrap()["text"], "one\n");
        let changed = ask("ws_copy", true, &[], None).unwrap();
        assert_eq!(changed["hidden"], 1);
        assert_eq!(
            changed["files"],
            json!([
                {"path":["src","a.txt"],"change":"Changed","folder":false},
                {"path":["new.txt"],"change":"New","folder":false},
            ])
        );
        let diff = ask("ws_copy", true, &["src"], Some("a.txt")).unwrap();
        assert!(diff["diff"].as_str().unwrap().contains("-one\n+two"), "{diff}");
        assert_eq!(ask("ws_main", true, &[], None).unwrap()["files"], json!([]));
        assert!(ask("ws_copy", true, &[], Some(".env")).is_err());
        for refused in ["ws_boxed", "ws_other", "ws_moved", "ws_missing"] {
            assert!(ask(refused, false, &[], None).is_err(), "{refused}");
        }
    }
}

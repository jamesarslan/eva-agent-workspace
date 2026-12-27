//! Owner-only project monitor for Work processes and agents started outside Eva.
//! Listings never read terminal text or process arguments. Neither the pane number,
//! process id nor folder supplied by a client can become a command target.
use axum::{
    extract::{DefaultBodyLimit, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Json, Response},
    routing::{get, post},
    Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;

use crate::{config::EvaConfig, db::EvaDb, projects, work_sessions::WorkSessionManager};

mod machine;
pub(crate) mod remote;
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
pub(crate) use machine::sample_test_child;
pub(crate) use machine::WorkProcess;
pub(crate) use machine::{others, screen_of};
use machine::{Host, Machine, Target};

#[derive(Clone)]
struct Monitor {
    cfg: Arc<EvaConfig>,
    db: EvaDb,
    work: Arc<WorkSessionManager>,
    signed_in: bool,
    scans: Arc<Semaphore>,
    writes: Arc<Semaphore>,
}

pub fn routes<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    db: EvaDb,
    bearer_configured: bool,
    work: Arc<WorkSessionManager>,
) -> Router<S> {
    Router::new()
        .route("/api/local/watch", get(list))
        .route("/api/local/watch/terminal", get(terminal))
        .route("/api/local/watch/control", post(control))
        .route("/api/local/watch/remote", post(remote::handle))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(Monitor {
            cfg,
            db,
            work,
            signed_in: bearer_configured,
            scans: Arc::new(Semaphore::new(4)),
            writes: Arc::new(Semaphore::new(1)),
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    project: String,
    #[serde(default)]
    work_only: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    project: String,
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    project: String,
    id: String,
    action: String,
    text: Option<String>,
}

struct Project {
    id: String,
    folder: PathBuf,
    children: Vec<PathBuf>,
    exact_folder: bool,
    sandbox: bool,
    actor: String,
}

impl Project {
    fn owns(&self, cwd: &Path) -> bool {
        if self.exact_folder {
            return cwd == self.folder;
        }
        cwd.starts_with(&self.folder) && !self.children.iter().any(|root| cwd.starts_with(root))
    }
}

#[derive(Debug)]
struct Failure(StatusCode, &'static str, &'static str);
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (
            self.0,
            [(header::CACHE_CONTROL, "private, no-store")],
            Json(json!({"code":self.1, "error":self.2})),
        )
            .into_response()
    }
}

type Result<T> = std::result::Result<T, Failure>;
const STALE: Failure = Failure(
    StatusCode::CONFLICT,
    "stale_target",
    "The terminal changed. Refresh and select the agent again.",
);
const BUSY: Failure = Failure(
    StatusCode::TOO_MANY_REQUESTS,
    "watch_busy",
    "Another watch request is in progress. Try again shortly.",
);
const DENIED: Failure = Failure(
    StatusCode::FORBIDDEN,
    "watch_denied",
    "This terminal or folder is not available for monitoring.",
);
const UNAVAILABLE: Failure = Failure(
    StatusCode::SERVICE_UNAVAILABLE,
    "watch_unavailable",
    "Could not check running agents on this computer.",
);
const INVALID: Failure = Failure(
    StatusCode::BAD_REQUEST,
    "invalid_input",
    "Send one plain prompt of up to 2,000 characters, or interrupt without text.",
);

fn reply(value: Value) -> Response {
    ([(header::CACHE_CONTROL, "private, no-store")], Json(value)).into_response()
}

fn prompt(input: &Input) -> Result<Option<&str>> {
    match (input.action.as_str(), input.text.as_deref()) {
        ("interrupt", None) => Ok(None),
        ("send", Some(text)) if !text.trim().is_empty()
            && !text.trim_start().starts_with(['/', '!'])
            && text.chars().count() <= 2000
            && !text.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) => Ok(Some(text)),
        _ => Err(INVALID),
    }
}

impl Monitor {
    fn project(&self, headers: &HeaderMap, id: &str) -> Result<Project> {
        if !self.signed_in || !self.cfg.terminal.enabled || id.is_empty() || id.len() > 128 {
            return Err(DENIED);
        }
        let actor = crate::check_cf_access(&self.cfg, headers).map_err(|_| DENIED)?;
        crate::terminal_api::verify_ws_origin(headers).map_err(|_| DENIED)?;
        // Read every boundary and the selected policy in one snapshot. Do not
        // drop hidden projects or ignore a malformed row when checking scope.
        let conn = self.db.open_conn().map_err(|_| UNAVAILABLE)?;
        let mut stmt = conn
            .prepare("SELECT id, folder, shown, sandbox_enabled FROM projects")
            .map_err(|_| UNAVAILABLE)?;
        let mut rows = stmt.query([]).map_err(|_| UNAVAILABLE)?;
        let mut selected = None;
        let mut children = Vec::new();
        while let Some(row) = rows.next().map_err(|_| UNAVAILABLE)? {
            let root = PathBuf::from(row.get::<_, String>(1).map_err(|_| UNAVAILABLE)?);
            if row.get::<_, String>(0).map_err(|_| UNAVAILABLE)? == id {
                if !row.get::<_, bool>(2).map_err(|_| UNAVAILABLE)? {
                    return Err(DENIED);
                }
                selected = Some((root, row.get::<_, bool>(3).map_err(|_| UNAVAILABLE)?));
            } else {
                children.push(root);
            }
        }
        let (root, sandbox) = selected.ok_or(DENIED)?;
        let folder =
            eva_terminal::resolve_cwd(Some(&root), &self.cfg.terminal.to_terminal_config())
                .map_err(|_| DENIED)?;
        // A registered project is stored canonical. Do not follow a replacement symlink.
        if folder != root || !folder.is_dir() {
            return Err(DENIED);
        }
        projects::check_project_folder(&folder, &projects::Home::current(), &self.db.data_dir())
            .map_err(|_| DENIED)?;
        children.retain(|child| child.starts_with(&folder));
        Ok(Project {
            id: id.into(),
            folder,
            children,
            exact_folder: false,
            sandbox,
            actor,
        })
    }
}

async fn list(
    State(st): State<Monitor>,
    headers: HeaderMap,
    Query(q): Query<Scope>,
) -> Result<Response> {
    let _slot = st.scans.try_acquire().map_err(|_| BUSY)?;
    let project = st.project(&headers, &q.project)?;
    let work = st
        .work
        .watch_processes(&project.id, |cwd| project.owns(cwd));
    let snapshot = if q.work_only && work.is_empty() {
        machine::Snapshot::default()
    } else {
        Host.discover(&project, !q.work_only).await?
    };
    let gpu = if cfg!(target_os = "linux") && (!work.is_empty() || !snapshot.sessions.is_empty()) {
        Host.gpu_usage().await
    } else {
        Default::default()
    };
    let resources = snapshot.resources(work, &gpu, std::process::id());
    Ok(reply(json!({
        "project":project.id, "folder":project.folder, "supported":machine::OUTSIDE_SUPPORTED || cfg!(windows),
        "work_process_only":cfg!(windows), "platform":std::env::consts::OS,
        "tmux":snapshot.tmux, "sessions":snapshot.sessions, "resources":resources,
        "sampled_at":snapshot.sampled_at, "outside_unavailable":snapshot.outside_unavailable,
    })))
}

async fn selected(machine: &impl Machine, p: &Project, id: &str) -> Result<Target> {
    if id.len() != 16 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(STALE);
    }
    machine
        .discover(p, true)
        .await?
        .sessions
        .into_iter()
        .find(|t| t.id == id && t.can_preview)
        .ok_or(STALE)
}

async fn terminal(
    State(st): State<Monitor>,
    headers: HeaderMap,
    Query(q): Query<Selection>,
) -> Result<Response> {
    let _slot = st.scans.try_acquire().map_err(|_| BUSY)?;
    let p = st.project(&headers, &q.project)?;
    let target = selected(&Host, &p, &q.id).await?;
    let text = Host.preview(&target).await?;
    // The pane might already be a shell or a new process. Fail closed before returning text.
    let p = st.project(&headers, &q.project)?;
    let checked = selected(&Host, &p, &q.id).await?;
    Ok(reply(
        json!({"text": text,"can_control":checked.can_control}),
    ))
}

async fn control(
    State(st): State<Monitor>,
    headers: HeaderMap,
    Json(body): Json<Input>,
) -> Result<Response> {
    let _slot = st.writes.try_acquire().map_err(|_| BUSY)?;
    let p = st.project(&headers, &body.project)?;
    let text = prompt(&body)?;
    let target = selected(&Host, &p, &body.id).await?;
    if !target.can_control || p.sandbox {
        return Err(DENIED);
    }
    let current = st.project(&headers, &body.project)?;
    if current.sandbox || current.folder != p.folder || !current.owns(&target.cwd) {
        return Err(STALE);
    }
    let result = Host.input(&target, text).await;
    st.db.append_audit(
        &p.actor,
        "watch_input",
        &format!(
            "project={} pid={} action={} delivered={}",
            p.id,
            target.pid,
            body.action,
            result.is_ok()
        ),
    );
    result?;
    Ok(reply(json!({"ok":true})))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn only_explicitly_enabled_canonical_projects_in_the_terminal_policy() {
        let temp = std::env::temp_dir().join(format!("watch-{}", uuid::Uuid::new_v4().simple()));
        let root = temp.join("repo");
        let data = temp.join("data");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let canonical = root.canonicalize().unwrap();
        let db = EvaDb::open(data.join("eva.db")).unwrap();
        let projects::AddOutcome::Added(p) = projects::add_project(&db, &canonical, None).unwrap()
        else {
            panic!()
        };
        let mut state = Monitor {
            work: Arc::new(WorkSessionManager::new(
                Arc::new(EvaConfig::default()),
                db.clone(),
            )),
            db,
            cfg: Arc::new(EvaConfig::default()),
            signed_in: true,
            scans: Arc::new(Semaphore::new(1)),
            writes: Arc::new(Semaphore::new(1)),
        };
        let headers = HeaderMap::new();
        assert_eq!(state.project(&headers, &p.id).unwrap().folder, canonical);
        let nested = canonical.join("second");
        std::fs::create_dir(&nested).unwrap();
        assert!(state.project(&headers, &p.id).unwrap().owns(&nested));
        let projects::AddOutcome::Added(child) =
            projects::add_project_with_sandbox(&state.db, &nested, None, true).unwrap()
        else {
            panic!()
        };
        let owner = state.project(&headers, &p.id).unwrap();
        assert!(!owner.owns(&nested));
        assert!(!owner.owns(&nested.join("src")));
        assert!(owner.owns(&canonical.join("second-copy")));
        let isolated = state.project(&headers, &child.id).unwrap();
        assert!(isolated.owns(&nested) && isolated.sandbox);
        projects::update_project(&state.db, &child.id, None, Some(false)).unwrap();
        assert!(!state.project(&headers, &p.id).unwrap().owns(&nested));
        assert!(state.project(&headers, &child.id).is_err());
        assert!(state.project(&headers, "unknown").is_err());
        state.signed_in = false;
        assert!(state.project(&headers, &p.id).is_err());
        state.signed_in = true;
        Arc::make_mut(&mut state.cfg).terminal.enabled = false;
        assert!(state.project(&headers, &p.id).is_err());
        let config = Arc::make_mut(&mut state.cfg);
        config.terminal.enabled = true;
        config.terminal.allowed_cwd_roots = vec![data.display().to_string()];
        assert!(state.project(&headers, &p.id).is_err());
        Arc::make_mut(&mut state.cfg)
            .terminal
            .allowed_cwd_roots
            .clear();
        let mut foreign = HeaderMap::new();
        foreign.insert(header::HOST, "localhost".parse().unwrap());
        foreign.insert(header::ORIGIN, "https://example.com".parse().unwrap());
        assert!(state.project(&foreign, &p.id).is_err());
        projects::update_project(&state.db, &p.id, None, Some(false)).unwrap();
        assert!(state.project(&headers, &p.id).is_err());
        drop(state);
        std::fs::remove_dir_all(&temp).unwrap();
    }
    #[test]
    fn bounded_interaction() {
        let input = |action: &str, text: Option<&str>| Input {
            project: "p".into(),
            id: "x".into(),
            action: action.into(),
            text: text.map(str::to_owned),
        };
        assert!(prompt(&input("interrupt", None)).is_ok());
        assert!(prompt(&input("interrupt", Some("override"))).is_err());
        assert!(prompt(&input("type", None)).is_err());
        assert!(prompt(&input("send", Some("Check today's plan — tack!"))).is_ok());
        for v in [
            "",
            "  ",
            "/exit",
            "  !cmd",
            "a\nb",
            "b\rc",
            "t\x1b",
            "\u{0085}",
            &"b".repeat(2001),
        ] {
            assert!(prompt(&input("send", Some(v))).is_err());
        }
        assert!(serde_json::from_value::<Input>(
            json!({"project":"a","action":"send","id":"b","pane":"%0"})
        )
        .is_err());
    }
}

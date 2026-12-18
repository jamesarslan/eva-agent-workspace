//! Configure an existing project's folder preferences where Eva actually runs.
//! The network route is an owner-initiated SSH client. The other end is a
//! separate Unix socket route, never an HTTP proxy. No notes cross this boundary.
use super::*;
use crate::{projects, remote_machines};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const COMMAND: &str = "eva project paired-memory";
const TTL: u64 = 120;
const TIMEOUT: u64 = 12;
const STALE: &str = "That check has expired or something changed. Check the folder again.";
const UNAVAILABLE: &str = "Could not verify this folder. Check the SSH connection and that a compatible Eva is running on the other computer with its local socket enabled.";
const NO_PROJECT: &str = "Choose an existing, visible project under your home folder in Eva on the other computer.";

type Pending<T> = Arc<Mutex<HashMap<String, (Instant, T)>>>;

fn issue<T>(pending: &Pending<T>, value: T, seconds: u64) -> String {
    let now = Instant::now();
    let mut store = pending.lock().unwrap_or_else(|e| e.into_inner());
    store.retain(|_, (expires, _)| *expires > now);
    if store.len() >= 128 {
        if let Some(id) = store
            .iter()
            .min_by_key(|(_, (expires, _))| *expires)
            .map(|(id, _)| id.clone())
        {
            store.remove(&id);
        }
    }
    let id = Uuid::new_v4().simple().to_string();
    store.insert(id.clone(), (now + Duration::from_secs(seconds), value));
    id
}

fn consume<T>(pending: &Pending<T>, id: &str) -> Option<T> {
    let (expires, value) = pending.lock().ok()?.remove(id)?;
    (expires > Instant::now()).then_some(value)
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Request {
    Check {
        machine: String,
        folder: String,
    },
    Apply {
        machine: String,
        folder: String,
        confirmation_id: String,
        enabled: bool,
        auto_practices: bool,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    confirmation_id: String,
    enabled: bool,
    auto_practices: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    folder: String,
    change: Option<Change>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    exists: bool,
    enabled: bool,
    auto_practices: bool,
    entry_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    confirmation_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Reply {
    Report(Report),
    Failure { status: u16 },
}

#[derive(PartialEq)]
struct Destination {
    actor: String,
    machine: String,
    folder: String,
    argv: Vec<String>,
}

type Checks = Pending<(Destination, String)>;

trait Transport: Clone + Send + Sync + 'static {
    fn exchange(&self, argv: &[String], body: &[u8]) -> impl std::future::Future<Output = Option<Vec<u8>>> + Send;
}

#[derive(Clone)]
struct Ssh;

impl Transport for Ssh {
    async fn exchange(&self, argv: &[String], body: &[u8]) -> Option<Vec<u8>> {
        tokio::time::timeout(Duration::from_secs(TIMEOUT), async {
            // Only the ordinary OpenSSH environment, never provider or daemon settings.
            let env = [
                "PATH",
                "HOME",
                "TMPDIR",
                "TEMP",
                "SystemRoot",
                "USERPROFILE",
                "SSH_AUTH_SOCK",
            ];
            let mut cmd = tokio::process::Command::new(&argv[0]);
            crate::hide_console_window_tokio(&mut cmd);
            let mut child = cmd
                .env_clear()
                .envs(env.into_iter().filter_map(|k| std::env::var_os(k).map(|v| (k, v))))
                .args(&argv[1..])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .ok()?;
            child.stdin.take()?.write_all(body).await.ok()?;
            let mut out = Vec::new();
            child.stdout.take()?.take(4097).read_to_end(&mut out).await.ok()?;
            (out.len() <= 4096 && child.wait().await.ok()?.success()).then_some(out)
        })
        .await
        .ok()?
    }
}

pub(super) fn routes(state: MemoryApiState) -> Router<MemoryApiState> {
    Router::new()
        .route("/api/local/memory/paired-project", post(proxy::<Ssh>))
        .with_state((state, Checks::default(), Ssh))
}

async fn proxy<T: Transport>(
    State((st, checks, transport)): State<(MemoryApiState, Checks, T)>,
    headers: HeaderMap,
    request: Result<Json<Request>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let owner = match crate::factories_api::owner(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    let Ok(Json(request)) = request else {
        return mem_err(
            StatusCode::BAD_REQUEST,
            "Check the computer and folder, then confirm both memory settings.",
        );
    };
    let (machine, folder, mut change) = match request {
        Request::Check { machine, folder } => (machine, folder, None),
        Request::Apply {
            machine,
            folder,
            confirmation_id,
            enabled,
            auto_practices,
        } => (
            machine,
            folder,
            Some(Change {
                confirmation_id,
                enabled,
                auto_practices,
            }),
        ),
    };
    if !valid_folder(&folder) {
        return mem_err(StatusCode::BAD_REQUEST, NO_PROJECT);
    }
    let home = st.db.data_dir();
    let saved = match remote_machines::folder_machine(&home, &machine) {
        Ok(m) if m.label == machine => m,
        Ok(_) => return mem_err(StatusCode::BAD_REQUEST, "Choose the saved computer by name."),
        Err(e) => return mem_err(StatusCode::BAD_REQUEST, e),
    };
    let Ok(mut argv) = remote_machines::ssh_probe_argv(&home, &saved, COMMAND) else {
        return mem_err(StatusCode::BAD_REQUEST, UNAVAILABLE);
    };
    argv.splice(
        1..1,
        ["-T", "-a", "-x", "-o", "ClearAllForwardings=yes"].map(String::from),
    );
    let destination = Destination {
        actor: owner,
        machine,
        folder: folder.clone(),
        argv,
    };
    if let Some(edit) = &mut change {
        let Some((prior, remote_id)) = consume(&checks, &edit.confirmation_id) else {
            return mem_err(StatusCode::CONFLICT, STALE);
        };
        if prior != destination {
            return mem_err(StatusCode::CONFLICT, STALE);
        }
        edit.confirmation_id = remote_id;
    }
    let input = Wire { folder, change };
    let body = serde_json::to_vec(&input).expect("serializable preferences");
    let reply = transport
        .exchange(&destination.argv, &body)
        .await
        .and_then(|bytes| serde_json::from_slice::<Reply>(&bytes).ok());
    let mut report = match reply {
        Some(Reply::Report(report)) => report,
        Some(Reply::Failure { status: 404 }) => return mem_err(StatusCode::NOT_FOUND, NO_PROJECT),
        Some(Reply::Failure { status: 409 }) => return mem_err(StatusCode::CONFLICT, STALE),
        _ => return mem_err(StatusCode::BAD_GATEWAY, UNAVAILABLE),
    };
    let remote_id = report.confirmation_id.take();
    if report.entry_count < 0
        || (!report.exists && (report.enabled || report.auto_practices || report.entry_count != 0))
        || match &input.change {
            Some(edit) => {
                remote_id.is_some()
                    || !report.exists
                    || report.enabled != edit.enabled
                    || report.auto_practices != edit.auto_practices
            }
            None => !remote_id
                .as_deref()
                .is_some_and(|id| id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())),
        }
    {
        return mem_err(StatusCode::BAD_GATEWAY, UNAVAILABLE);
    }
    let mut out = json!(report);
    out["machine"] = json!(saved.label);
    out["target"] = json!(saved.target);
    out["port"] = json!(saved.port);
    out["folder"] = json!(input.folder);
    if let Some(id) = remote_id {
        out["confirmation_id"] = json!(issue(&checks, (destination, id), TTL));
        out["expires_in_seconds"] = json!(TTL);
    }
    Json(out).into_response()
}

fn valid_folder(folder: &str) -> bool {
    folder.starts_with('/')
        && folder.len() <= 1024
        && folder.trim() == folder
        && !folder.chars().any(char::is_control)
        && folder[1..]
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
}

// The second check stays on the project host. Reconnecting to a different
// daemon, even through the same SSH alias, cannot satisfy this confirmation.
#[derive(PartialEq)]
struct Snapshot {
    folder: String,
    project: String,
    #[cfg(unix)]
    directory: (u64, u64),
    scope: Option<MemoryScope>,
}

type Approvals = Pending<Snapshot>;

pub(crate) fn socket_routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    Router::new()
        .route("/api/local/projects/paired-memory", post(socket))
        .with_state((MemoryApiState { cfg, db }, Approvals::default()))
}

async fn socket(
    State((st, pending)): State<(MemoryApiState, Approvals)>,
    headers: HeaderMap,
    Json(request): Json<Wire>,
) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    match host(&st.db, &projects::Home::current(), &pending, request) {
        Ok(report) => Json(report).into_response(),
        Err(status) => (status, Json(json!({"status":status.as_u16()}))).into_response(),
    }
}

fn host(db: &EvaDb, home: &projects::Home, pending: &Approvals, request: Wire) -> Result<Report, StatusCode> {
    use rusqlite::TransactionBehavior::{Deferred, Immediate};
    const MISSING: StatusCode = StatusCode::NOT_FOUND;
    const CONFLICT: StatusCode = StatusCode::CONFLICT;
    const FAILED: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;

    let Wire { folder, change } = request;
    if !valid_folder(&folder) {
        return Err(MISSING);
    }
    let mut conn = db.open_conn().map_err(|_| FAILED)?;
    let tx = conn
        .transaction_with_behavior(if change.is_some() { Immediate } else { Deferred })
        .map_err(|_| FAILED)?;
    let path = projects::resolve_in_home(&folder, home).map_err(|_| MISSING)?;
    if path.to_str() != Some(&folder) || projects::check_project_folder(&path, home, &db.data_dir()).is_err() {
        return Err(MISSING);
    }
    let project = tx
        .query_row("SELECT id FROM projects WHERE folder=?1 AND shown=1", [&folder], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|_| FAILED)?
        .ok_or(MISSING)?;
    let sid = scope_id_for_normalized(&folder);
    let scope = load_scope_by_id(&tx, &sid).map_err(|_| FAILED)?;
    if scope
        .as_ref()
        .is_some_and(|s| s.kind != "folder" || s.path.as_ref() != Some(&folder))
    {
        return Err(CONFLICT);
    }
    let mut report = Report {
        exists: scope.is_some(),
        enabled: scope.as_ref().is_some_and(|s| s.enabled),
        auto_practices: scope.as_ref().is_some_and(|s| s.auto_practices),
        entry_count: scope.as_ref().map_or(0, |s| s.entry_count),
        confirmation_id: None,
    };
    let current = Snapshot {
        folder,
        project,
        scope,
        #[cfg(unix)]
        directory: {
            use std::os::unix::fs::MetadataExt;
            let info = path.metadata().map_err(|_| MISSING)?;
            (info.dev(), info.ino())
        },
    };
    if let Some(edit) = change {
        if consume(pending, &edit.confirmation_id).as_ref() != Some(&current)
            || (!edit.enabled && edit.auto_practices && !report.auto_practices)
        {
            return Err(CONFLICT);
        }
        tx.execute(
            "INSERT INTO memory_scopes (id,kind,path,label,enabled,auto_practices,updated_at)
             VALUES (?1,'folder',?2,?3,?4,?5,?6)
             ON CONFLICT(id) DO UPDATE SET enabled=excluded.enabled,
               auto_practices=excluded.auto_practices, updated_at=excluded.updated_at",
            params![
                sid,
                current.folder,
                projects::default_name(&path),
                edit.enabled,
                edit.auto_practices,
                now_iso()
            ],
        )
        .map_err(|_| FAILED)?;
        report.exists = true;
        report.enabled = edit.enabled;
        report.auto_practices = edit.auto_practices;
    } else {
        // Allow for a round trip on either side of the shorter owner confirmation.
        report.confirmation_id = Some(issue(pending, current, TTL + 2 * TIMEOUT));
    }
    tx.commit().map_err(|_| FAILED)?;
    Ok(report)
}

#[cfg(all(test, unix))]
mod tests;

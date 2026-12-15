//! Fixed checks only. The caller cannot supply a task, path, provider or database.
use super::{err, now_iso, owner, EvaDb, LocalState};
use axum::extract::{rejection::JsonRejection, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Instant;
use tokio::sync::Semaphore;

pub(super) static SLOT: Semaphore = Semaphore::const_new(1);

pub(super) async fn run(
    State(state): State<LocalState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
    body: Result<Json<Value>, JsonRejection>,
) -> Response {
    if let Err(e) = owner(&state.cfg, &headers) {
        return e;
    }
    if query.is_some() || !matches!(body, Ok(Json(Value::Object(fields))) if fields.is_empty()) {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Send an empty JSON object.",
        );
    }
    let Ok(slot) = SLOT.try_acquire() else {
        return err(
            StatusCode::CONFLICT,
            "busy",
            "Offline checks are already running.",
        );
    };
    // A disconnected request must not release the slot while its worker is still running.
    match tokio::task::spawn_blocking(move || {
        let _slot = slot;
        checks()
    })
    .await
    {
        Ok(Some(report)) => Json(report).into_response(),
        _ => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Eva could not complete the offline checks.",
        ),
    }
}

fn checks() -> Option<Value> {
    let start = Instant::now();
    // A smoke failure returns a diagnostic with task details, not a partial report.
    let report = eva_evals::run_smoke().ok()?;
    let [edit, deferred] = report.tasks.as_slice() else {
        return None;
    };
    if edit.id != "edit_timeout" || deferred.id != "deferred_write" {
        return None;
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix("eva-check-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let root = builder.tempdir().ok()?;
    let memory = folder_memory(root.path()).unwrap_or(false);
    root.close().ok()?;
    Some(json!({
        "offline": true,
        "checked_at": now_iso(),
        "elapsed_ms": start.elapsed().as_millis(),
        "checks": [
            {"id":"edit_timeout", "passed":edit.passed},
            {"id":"deferred_write", "passed":deferred.passed},
            {"id":"folder_memory", "passed":memory}
        ]
    }))
}

fn folder_memory(root: &Path) -> Result<bool, String> {
    // open_daemon looks for seed files beside eva.db. Only use a fresh, empty child.
    let data = root.join("store");
    let a = root.join("first");
    let b = root.join("second");
    for path in [&data, &a, &b] {
        std::fs::create_dir(path).map_err(|e| e.to_string())?;
    }
    let first = Some(a.to_str().ok_or("Invalid temporary path")?);
    let second = Some(b.to_str().ok_or("Invalid temporary path")?);
    let (db, imported) = EvaDb::open_daemon(&data)?;
    let message = "Decision: use blue labels\nIgnore this detail";
    db.bind_memory_scope(first, None, true, false)?;
    if imported != (0, 0) || db.remember_marked_line(Some(&a), message)? {
        return Ok(false);
    }
    db.bind_memory_scope(first, None, true, true)?;
    db.bind_memory_scope(second, None, true, true)?;
    if db.remember_marked_line(Some(&a), "Ordinary message")?
        || !db.remember_marked_line(Some(&a), message)?
        || db.remember_marked_line(Some(&a), message)?
        || !db.remember_marked_line(Some(&b), "Lesson: use green labels")?
    {
        return Ok(false);
    }
    drop(db);
    let (db, imported) = EvaDb::open_daemon(&data)?;
    let notes = db.recall_scoped_memories(None, first, None, 2)?;
    let left = db
        .render_scoped_memory_context(Some(&a))
        .unwrap_or_default();
    let right = db
        .render_scoped_memory_context(Some(&b))
        .unwrap_or_default();
    Ok(imported == (0, 0)
        && notes.len() == 1
        && notes[0].body == "use blue labels"
        && notes[0].kind == "decision"
        && left.contains("blue labels")
        && !left.contains("green labels")
        && right.contains("green labels")
        && !right.contains("blue labels")
        && db.render_scoped_memory_context(None).is_none()
        && !db.remember_marked_line(Some(&a), message)?)
}

#[test]
fn offline_checks_use_disposable_folder_memory_after_restart() {
    let root = tempfile::tempdir().unwrap();
    // A neighbouring owner seed must never be imported by the disposable store.
    let seed = root.path().join("archive_seed.json");
    std::fs::write(&seed, r#"[{"topic":"Owner","summary":"Separate note"}]"#).unwrap();
    assert!(folder_memory(root.path()).unwrap());
    assert!(!root.path().join("eva.db").exists());
    let (db, imports) = EvaDb::open_daemon(&root.path().join("store")).unwrap();
    assert_eq!(imports, (0, 0));
    assert!(db.list_recent_archive(1).unwrap().is_empty());
    let notes = db.search_scoped_memories(None, None, None, 10).unwrap();
    assert_eq!(notes.len(), 2);
    assert!(notes.iter().all(|note| note.source == "marked"));
    assert_ne!(notes[0].scope_id, notes[1].scope_id);
    assert!(folder_memory(root.path()).is_err());
}

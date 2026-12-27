//! What a step did, beyond its row: for the window that Ctrl+O opens in a terminal.

use std::path::{Path as File, PathBuf};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use eva_harness::StepDetail;
use serde_json::{json, Value};

use crate::config::EvaConfig;
use crate::db::EvaDb;
use crate::shown_change::without_secrets;
use crate::work_sessions::WorkSessionManager;
use crate::work_sessions_api::{check_owner, map_err};

/// More of an output than this is not sent. Its end tells how it went.
const MOST: usize = 256 * 1024;

#[derive(Clone)]
struct Steps {
    cfg: Arc<EvaConfig>,
    db: EvaDb,
    manager: Arc<WorkSessionManager>,
}

pub(crate) fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb, manager: Arc<WorkSessionManager>) -> Router<S> {
    Router::new()
        .route("/api/local/work-sessions/{id}/steps/{step}", get(of_work))
        .route("/api/dots/{id}/threads/{thread_id}/steps/{step}", get(of_chat))
        .with_state(Steps { cfg, db, manager })
}

async fn of_work(State(st): State<Steps>, headers: HeaderMap, Path((id, step)): Path<(String, String)>) -> Response {
    if let Err(refused) = check_owner(&st.cfg, &headers) {
        return refused;
    }
    if let Err(e) = st.manager.get_session(&id) {
        return map_err(e);
    }
    let file = st.db.data_dir().join("work-native").join(format!("{id}.jsonl"));
    answer(st.db, vec![file], step).await
}

async fn of_chat(State(st): State<Steps>, headers: HeaderMap, Path((agent, thread, step)): Path<(String, String, String)>) -> Response {
    if let Err(refused) = check_owner(&st.cfg, &headers) {
        return refused;
    }
    let files = crate::chat_history::session_files(&st.db.data_dir(), &agent, &thread);
    answer(st.db, files, step).await
}

async fn answer(db: EvaDb, files: Vec<PathBuf>, step: String) -> Response {
    let found = tokio::task::spawn_blocking(move || {
        let of = |file: &PathBuf| detail(file, &step, |text| db.secrets_vault.scrub_output(text));
        files.iter().find_map(of)
    });
    match found.await.ok().flatten() {
        Some(detail) => ([(header::CACHE_CONTROL, "no-store")], Json(detail)).into_response(),
        None => (StatusCode::NOT_FOUND, Json(json!({"error": "Only this line of the step was kept."}))).into_response(),
    }
}

/// The step as the terminal gets it, without any value that Eva hides.
fn detail(file: &File, step: &str, safe: impl Fn(&str) -> String) -> Option<Value> {
    let kept = StepDetail::of(file, step).ok().flatten()?;
    let changed = kept.rows.len();
    // Lines that cannot be shown without a secret count as missing.
    let rows = without_secrets(kept.rows, &safe).unwrap_or_default();
    let more = kept.more + changed - rows.len();
    let output = safe(&kept.output);
    let (output, cut) = end_of(&output, kept.cut);
    let input = safe(&eva_approvals::step_input(&kept.tool, &kept.arguments));
    Some(json!({"input": input, "output": output, "rows": rows, "more": more, "cut": cut}))
}

/// The end of a very long output, from the start of a line, and how many lines are missing then.
fn end_of(output: &str, cut: usize) -> (&str, usize) {
    let Some(from) = output.len().checked_sub(MOST).filter(|from| *from > 0) else { return (output, cut) };
    let from = (from..=output.len()).find(|at| output.is_char_boundary(*at)).unwrap_or(output.len());
    let from = output[from..].find('\n').map_or(from, |at| from + at + 1);
    (&output[from..], cut + output[..from].lines().count())
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_harness::{Kept, Message, Session};

    #[test]
    fn a_step_comes_with_its_lines_and_without_a_secret() {
        let folder = tempfile::tempdir().unwrap();
        let mut session = Session::create(folder.path(), "demo").unwrap();
        let call = |id: &str, name: &str, arguments: Value| eva_harness::ToolCall { id: id.into(), name: name.into(), arguments: arguments.to_string(), provider_data: None };
        session.append_message(Message::user("Go on")).unwrap();
        let calls = vec![call("a", "run_command", json!({"program": "cat", "args": ["SECRET"]})), call("b", "edit_file", json!({"path": "a.txt"}))];
        session.append_message(Message::assistant("", None, calls)).unwrap();
        session.append_message(Message::tool_result("a", "run_command", "one\nSECRET\n[eva: 900 bytes left out here (lines 3-12 of 20)]\nend", false)).unwrap();
        let file = folder.path().join("a.txt");
        std::fs::write(&file, "old\n").unwrap();
        Kept::beside(session.path()).write(1, "b", &file, "a.txt", "SECRET\n").unwrap();
        let hide = |text: &str| text.replace("SECRET", "[hidden]");
        let shown = detail(session.path(), "a", hide).unwrap();
        assert_eq!((&shown["input"], &shown["cut"]), (&json!("cat [hidden]"), &json!(10)));
        assert!(shown["output"].as_str().unwrap().starts_with("one\n[hidden]\n") && shown["rows"] == json!([]));
        let shown = detail(session.path(), "b", hide).unwrap();
        assert_eq!((&shown["input"], &shown["more"]), (&json!("a.txt"), &json!(0)));
        assert_eq!(shown["rows"][1], json!({"sign": "+", "line": 1, "text": "[hidden]"}));
        assert_eq!(detail(session.path(), "c", hide), None);
        assert_eq!(detail(&folder.path().join("none.jsonl"), "a", hide), None);
    }

    #[test]
    fn of_a_very_long_output_the_end_comes_in_whole_lines() {
        let long = (0..40_000).map(|n| format!("line {n}\n")).collect::<String>();
        let (end, cut) = end_of(&long, 5);
        assert!(end.len() <= MOST && end.starts_with("line ") && end.ends_with("line 39999\n"));
        assert_eq!(cut - 5 + end.lines().count(), 40_000);
        assert_eq!(end_of("short", 0), ("short", 0));
    }
}

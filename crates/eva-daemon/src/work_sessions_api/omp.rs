//! Routes that only an OMP session has.
use super::*;

pub(super) fn routes() -> Router<WorkSessionsApiState> {
    Router::new()
        .route("/api/local/work-sessions/omp-skills", get(skills))
        .route("/api/local/work-sessions/{id}/commands", get(commands))
        .route("/api/local/work-sessions/{id}/shorten", post(shorten))
        .route("/api/local/work-sessions/{id}/copy", post(copy))
        .route("/api/local/work-sessions/{id}/export", get(export))
        .route("/api/local/work-sessions/{id}/helper", get(helper).post(helper_action))
}

#[derive(Deserialize)]
struct SkillQuery {
    #[serde(default)]
    project_id: String,
}

async fn skills(State(st): State<WorkSessionsApiState>, headers: HeaderMap, Query(q): Query<SkillQuery>) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    match tokio::task::spawn_blocking(move || st.protected(st.manager.omp_skill_choices(&q.project_id))).await {
        Ok(list) => work_list_response(list),
        Err(_) => map_err(WorkSessionError::Internal("Could not read the skills.".into())),
    }
}

async fn commands(State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath(id): AxumPath<String>) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    match st.manager.omp_commands(&id).await {
        Ok(list) => work_list_response(st.protected(list)),
        Err(e) => map_err(e),
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ShortenBody {
    focus: String,
}

async fn shorten(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<ShortenBody>>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let focus = body.map(|Json(b)| b.focus.trim().to_string()).filter(|f| !f.is_empty());
    if st.manager.is_native(&id) {
        let (manager, cfg) = (Arc::clone(&st.manager), Arc::clone(&st.cfg));
        let done = tokio::task::spawn_blocking(move || manager.native_shorten(&cfg, &actor, &id, focus.as_deref())).await;
        return match done.unwrap_or_else(|_| Err(WorkSessionError::Internal("Eva stopped in the middle of this.".into()))) {
            Ok(done) => Json(done).into_response(),
            Err(e) => map_err(e),
        };
    }
    match st.manager.shorten_history_with(&actor, &id, focus).await {
        Ok(session) => Json(json!({"ok":true, "session":session})).into_response(),
        Err(e) => map_err(e),
    }
}

async fn copy(State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath(id): AxumPath<String>) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match st.manager.copy_omp_session(&actor, &id).await {
        Ok(session) => Json(json!({"ok":true, "session":session})).into_response(),
        Err(e) => map_err(e),
    }
}

/// OMP's page has scripts of its own, so it is only ever a download and never opens in Eva.
async fn export(State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath(id): AxumPath<String>) -> Response {
    use axum::http::header;
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    match st.manager.export_omp_session(&id).await {
        Ok(page) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CONTENT_DISPOSITION, "attachment; filename=\"omp-session.html\""),
                (header::CACHE_CONTROL, "no-store"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            page,
        )
            .into_response(),
        Err(e) => map_err(e),
    }
}

#[derive(Deserialize)]
struct HelperQuery {
    helper: String,
    #[serde(default)]
    from: u64,
}

async fn helper(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<HelperQuery>,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    match st.manager.omp_helper(&id, &q.helper, q.from).await {
        Ok(record) => work_list_response(st.protected(record)),
        Err(e) => map_err(e),
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum HelperAction {
    Stop { helper: String },
    Message { helper: String, message: String },
}

async fn helper_action(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<HelperAction>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let done = match body {
        HelperAction::Stop { helper } => st.manager.stop_omp_helper(&actor, &id, &helper).await,
        HelperAction::Message { helper, message } => st.manager.tell_omp_helper(&actor, &id, &helper, &message).await,
    };
    match done {
        Ok(()) => Json(json!({"ok":true})).into_response(),
        Err(e) => map_err(e),
    }
}

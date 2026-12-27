//! The apps the agent of a Work session may use.
use super::*;

pub(super) fn routes() -> Router<WorkSessionsApiState> {
    Router::new().route("/api/local/work-sessions/{id}/apps", get(apps))
}

async fn apps(State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath(id): AxumPath<String>) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    let manager = Arc::clone(&st.manager);
    match tokio::task::spawn_blocking(move || manager.session_apps(&id)).await {
        Ok(Ok(list)) => work_list_response(st.protected(list)),
        Ok(Err(e)) => map_err(e),
        Err(_) => map_err(WorkSessionError::Internal("Eva could not read the connected apps. Try again.".into())),
    }
}

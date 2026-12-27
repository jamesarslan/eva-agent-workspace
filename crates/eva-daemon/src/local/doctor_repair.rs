//! `POST /api/local/doctor/repair`: one safe repair, picked by the name of its check.
use super::{err, owner, plugin_desktop::same_computer, LocalState};
use crate::self_check;
use axum::extract::{rejection::JsonRejection, ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::Extension;
use serde::Deserialize;
use std::net::SocketAddr;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RepairRequest {
    id: String,
    /// Say what a repair would do and change nothing.
    #[serde(default)]
    dry_run: bool,
    /// The repair as the person saw it. When it is another one by now, nothing is changed.
    #[serde(default)]
    shown: Option<String>,
}

pub(super) async fn run(
    State(state): State<LocalState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: Result<Json<RepairRequest>, JsonRejection>,
) -> Response {
    let actor = match owner(&state.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    let Ok(Json(request)) = body else {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Send the name of one check as \"id\".");
    };
    let ends_a_program = request.id == eva_doctor::HIDDEN_BROWSER && !request.dry_run;
    if ends_a_program && !same_computer(peer.map(|Extension(ConnectInfo(addr))| addr), &headers) {
        return err(StatusCode::FORBIDDEN, "forbidden", "Open Eva on the computer where she runs to end that copy of your browser.");
    }
    let Some(db) = state.db.clone() else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "unavailable", "Repairs are not available here.");
    };
    let result = tokio::task::spawn_blocking(move || {
        let result = self_check::repair(&state.cfg, &db.data_dir(), &request.id, request.shown, request.dry_run)?;
        if !request.dry_run {
            db.append_audit(&actor, "doctor_repair", &format!("check={} outcome={}", result.id, result.outcome));
        }
        Some(result)
    })
    .await;
    match result {
        Ok(Some(result)) => Json(result).into_response(),
        Ok(None) => err(StatusCode::NOT_FOUND, "not_found", "Eva has no check with that name."),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "The repair stopped before it finished. Run the checks again."),
    }
}

#[cfg(test)]
mod tests {
    use crate::config::{EvaConfig, SETTINGS_FILE};
    use crate::db::EvaDb;
    use serde_json::{json, Value};
    use std::sync::Arc;

    fn post(url: &str, email: &str, body: Value) -> (u16, Value) {
        let request = ureq::post(url).set("Cf-Access-Authenticated-User-Email", email);
        match request.send_json(body) {
            Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_json().unwrap()),
            Err(e) => panic!("{e}"),
        }
    }

    #[tokio::test]
    async fn the_owner_previews_and_runs_one_repair_and_nobody_else_can() {
        let dir = tempfile::tempdir().unwrap();
        // The sentence about a repair names the folder twice, so a long name makes a long request.
        let data_dir = dir.path().join("long-folder-name-".repeat(12));
        std::fs::create_dir(&data_dir).unwrap();
        let file = data_dir.join(SETTINGS_FILE);
        std::fs::write(&file, "[server\n").unwrap();
        std::fs::write(data_dir.join(eva_doctor::LAST_GOOD_SETTINGS_FILE), "owner_name = \"Alex\"\n").unwrap();
        let db = EvaDb::open(data_dir.join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let app: axum::Router = crate::local::routes_with_db(Arc::new(cfg), db.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/local/doctor/repair", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let owner = "owner@example.com";
            assert_eq!(post(&url, "other@example.com", json!({"id": "settings-file"})).0, 403);
            assert_eq!(post(&url, owner, json!({"id": "no-such-check"})).0, 404);
            assert_eq!(post(&url, owner, json!({"id": "settings-file", "path": "/"})).0, 400);

            let (code, planned) = post(&url, owner, json!({"id": "settings-file", "dry_run": true}));
            assert_eq!((code, planned["outcome"].as_str()), (200, Some("planned")), "{planned}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "[server\n");

            // The person read about another repair, so this one waits.
            let (code, other) = post(&url, owner, json!({"id": "settings-file", "shown": "Make the file private."}));
            assert_eq!((code, other["outcome"].as_str()), (200, Some("skipped")), "{other}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "[server\n");

            let shown = planned["changes"][0].clone();
            let (code, done) = post(&url, owner, json!({"id": "settings-file", "shown": shown}));
            assert_eq!((code, done["outcome"].as_str()), (200, Some("repaired")), "{done}");
            assert_eq!(done["after"]["status"], "ok", "{done}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "owner_name = \"Alex\"\n");

            // Only a press on this computer may end a program. This request comes from no page.
            let (code, refused) = post(&url, owner, json!({"id": "hidden-browser"}));
            assert_eq!(code, 403, "{refused}");

            // Checks about sign-ins, model servers and other programs are never repaired.
            let (_, left) = post(&url, owner, json!({"id": "docker"}));
            assert_eq!(left["outcome"], "skipped", "{left}");
        })
        .await
        .unwrap();
        let audit = db.list_audit(10).unwrap();
        assert!(audit.iter().any(|a| format!("{a:?}").contains("check=settings-file outcome=repaired")), "{audit:?}");
    }
}

//! An owner chooses an image model once on the computer doing the work.
//! A single request cannot choose a project or supply provider credentials.
use super::*;
use eva_images::{Choice, Model};
use eva_router::LaneKind;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Check,
    Save { choice: Choice },
}

fn project(cfg: &EvaConfig) -> Option<String> {
    cfg.effective_lanes()
        .into_iter()
        .find_map(|lane| match lane.kind {
            LaneKind::Vertex {
                project_id,
                api_key: None,
                credentials_file: None,
                ..
            } if lane.enabled && !project_id.is_empty() => Some(project_id),
            _ => None,
        })
}

pub(super) async fn get(State(s): State<LocalState>, headers: HeaderMap) -> Response {
    if let Err(denied) = owner(&s.cfg, &headers) {
        return denied;
    }
    let Some(db) = s.db else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            "Image settings unavailable.",
        );
    };
    let choice = eva_images::current(&db.data_dir());
    Json(json!({"choice":choice})).into_response()
}

pub(super) async fn post(State(s): State<LocalState>, headers: HeaderMap, body: Bytes) -> Response {
    let actor = match owner(&s.cfg, &headers) {
        Ok(actor) => actor,
        Err(denied) => return denied,
    };
    let Some(db) = s.db else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            "Image settings unavailable.",
        );
    };
    let Ok(change) = serde_json::from_slice::<Change>(&body) else {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Check the image settings.",
        );
    };
    let project = project(&s.cfg);
    let response = tokio::task::spawn_blocking(move || match change {
        Change::Check => {
            // A real generation alone can verify quota and image entitlement.
            let codex = eva_images::ready(Model::Codex, None);
            let antigravity = eva_images::ready(Model::Antigravity, None);
            let vertex = eva_images::ready(Model::Banana, project.as_deref());
            Json(json!({"codex":codex,"antigravity":antigravity,"vertex":vertex})).into_response()
        }
        Change::Save { choice } => {
            let home = db.data_dir();
            if choice.model != Model::Off && !eva_images::ready(choice.model, project.as_deref()) {
                return err(
                    StatusCode::CONFLICT,
                    "unavailable",
                    "No matching image account is ready. Check sign-in or choose another model.",
                );
            }
            let local =
                std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").map(std::path::PathBuf::from);
            match eva_images::save(&home, choice, project.as_deref(), local.as_deref()) {
                Ok(choice) => {
                    let note = format!(
                        "Changed image settings. Model {:?}. MCP {}. WhatsApp {}.",
                        choice.model, choice.mcp, choice.whatsapp
                    );
                    db.append_audit(&actor, "image_model", &note);
                    Json(json!({"choice":choice})).into_response()
                }
                Err(reason) => err(StatusCode::CONFLICT, "image_settings", reason),
            }
        }
    })
    .await;
    response.unwrap_or_else(|_| {
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "image_settings",
            "Could not check the image settings.",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_named_image_option_and_explicit_grants_can_be_saved() {
        let mut choice = serde_json::to_value(Choice::default()).unwrap();
        let change =
            |v: &Value| serde_json::from_value::<Change>(json!({"action":"save","choice":v}));
        assert!(change(&choice).is_ok());
        choice["model"] = json!("https://example.com");
        assert!(change(&choice).is_err());
        choice["model"] = json!("automatic");
        choice["project"] = json!("other");
        assert!(change(&choice).is_err());
    }
}

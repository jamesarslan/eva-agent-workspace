//! Owner-only editor for the same presets as `eva native`. Return model
//! labels and IDs only. Neither commands nor credentials cross this boundary.
use super::*;
use eva_helpers::presets::{self, Change};
use sha2::{Digest, Sha256};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewedChange {
    revision: String,
    change: Change,
}

// Keep requests small even when the owner has many saved presets.
fn revision(list: &presets::Catalog) -> String {
    format!("{:x}", Sha256::digest(json!(list).to_string()))
}

fn catalog(cfg: &EvaConfig, db: &EvaDb, body: Option<Bytes>) -> Result<Value, String> {
    let dir = db.data_dir();
    let lanes = preset_lanes(cfg, db);
    let list = match body {
        None => presets::load(&dir)?,
        Some(body) => {
            let request: ReviewedChange = serde_json::from_slice(&body)
                .map_err(|_| "Check the Native preset request and try again.")?;
            if let Change::Pin { agent, .. } = &request.change {
                let prefs = crate::agent_spaces::load(db, agent)?;
                if db.get_dot(agent)?.is_none() || prefs.as_ref().is_some_and(|p| p.archived) {
                    return Err("Choose an existing, unarchived agent.".into());
                }
                if prefs.as_ref().is_some_and(|p| p.has_own_model()) {
                    return Err("Set this agent’s main model to Automatic before pinning a preset.".into());
                }
                if crate::local::native_lane_default(db).is_some()
                    || !matches!(crate::local::checked_provider_default(db, "eva"), Ok(None))
                {
                    return Err("A provider account is pinned for Native. Review that selection in Models first.".into());
                }
            }
            presets::update_reviewed(
                &dir,
                request.change,
                |list| revision(list) == request.revision,
                |p| {
                    for id in std::iter::once(&p.primary).chain(&p.worker).chain(p.routes.values()) {
                        if lanes.iter().filter(|l| l.id == *id).count() != 1 {
                            return Err(format!(
                                "Native model {id} is unavailable. Choose a ready model."
                            ));
                        }
                    }
                    Ok(())
                },
            )?
        }
    };
    let choices: Vec<_> = lanes
        .iter()
        .map(|l| json!({"id": l.id, "label": l.display_label(&l.id)}))
        .collect();
    Ok(json!({
        "revision":revision(&list), "pins":list.pins, "active":list.active, "presets":list.presets, "lanes":choices, "roles":presets::ROLES, "tools":presets::TOOLS
    }))
}

async fn run(state: LocalState, headers: HeaderMap, body: Option<Bytes>) -> Response {
    if let Err(r) = owner(&state.cfg, &headers) {
        return r;
    }
    let Some(db) = state.db else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            "Open Eva’s data folder first.",
        );
    };
    match tokio::task::spawn_blocking(move || catalog(&state.cfg, &db, body)).await {
        Ok(Ok(value)) => ([("cache-control", "no-store")], Json(value)).into_response(),
        Ok(Err(message)) if message == presets::STALE => {
            err(StatusCode::CONFLICT, "native_presets_changed", message)
        }
        Ok(Err(message)) => err(StatusCode::BAD_REQUEST, "native_preset", message),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Could not open Native presets.",
        ),
    }
}

pub(super) async fn list(State(s): State<LocalState>, h: HeaderMap) -> Response {
    run(s, h, None).await
}

pub(super) async fn change(State(s): State<LocalState>, h: HeaderMap, b: Bytes) -> Response {
    run(s, h, Some(b)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_presets_follow_live_file_lanes_and_their_credential_readiness() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let cfg: EvaConfig = toml::from_str(r#"
            [[lanes]]
            id = "plan"
            kind = "codex"
            model = "demo-large"
            [[lanes]]
            id = "mixed"
            kind = "codex"
            model = "demo-large"
            api_key_env = "DEMO_KEY"
        "#).unwrap();
        let key = dir.path().join("private-path.txt");
        std::fs::write(&key, "made-up-vertex-key-file-123\n").unwrap();
        let lane = serde_json::from_value(json!({
            "id": "cloud", "kind": "vertex", "model": "gemini-4-carbon",
            "api_key_file": key, "thinking_level": "high"
        })).unwrap();
        cfg.add_live_lane(lane);
        let post = || {
            let list = catalog(&cfg, &db, None).unwrap();
            assert!(!list.to_string().contains("private-path"));
            assert!(!list["lanes"].as_array().unwrap().iter().any(|l| l["id"] == "mixed"));
            let body = json!({"revision":list["revision"], "change":{"action":"add",
                "preset":{"name":"daily","primary":"cloud","worker":"plan"}}});
            catalog(&cfg, &db, Some(Bytes::from(body.to_string())))
        };
        assert!(post().is_ok());
        std::fs::remove_file(&key).unwrap();
        cfg.recheck_lane_keys(|_| None, None);
        let list = catalog(&cfg, &db, None).unwrap();
        assert!(!list["lanes"].as_array().unwrap().iter().any(|l| l["id"] == "cloud"));
        let body = json!({"revision":list["revision"], "change":{"action":"use","name":"daily"}});
        assert!(catalog(&cfg, &db, Some(Bytes::from(body.to_string()))).is_err());
    }

    #[test]
    fn native_preset_api_shares_cli_choices_without_exposing_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        for id in ["main", "quick", "off", "dupe", "dupe"] {
            let mut lane =
                crate::tests::make_openai_lane(id, id, "http://127.0.0.1:8080/v1", id, false);
            lane.enabled = id != "off";
            cfg.lanes.push(lane);
        }
        let send = |body: Value| catalog(&cfg, &db, Some(Bytes::from(body.to_string())));
        let post = |change: Value| {
            let seen = catalog(&cfg, &db, None).unwrap();
            send(json!({"change":change,"revision":seen["revision"]}))
        };
        let list = catalog(&cfg, &db, None).unwrap();
        assert!(send(json!({"change":{"action":"clear"}})).is_err());
        assert_eq!(list["lanes"].as_array().unwrap().len(), 2);
        assert!(list["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|l| l.as_object().unwrap().len() == 2));
        for id in ["missing", "dupe", "off"] {
            assert!(post(
                json!({"action":"add","preset":{"name":"test","primary":"main","worker":id}})
            )
            .is_err());
        }
        let list = post(
            json!({"action":"add","preset":{"name":"test","primary":"main","worker":"quick"}}),
        )
        .unwrap();
        assert!(list["active"].is_null());
        let before = list["revision"].clone();
        let list = post(json!({"action":"use","name":"test"})).unwrap();
        assert_eq!(list["active"], "test");
        assert_eq!(
            send(json!({"change":{"action":"clear"},"revision":before})).unwrap_err(),
            presets::STALE
        );
        assert_eq!(
            presets::selected(&db.data_dir(), None)
                .unwrap()
                .unwrap()
                .worker
                .unwrap(),
            "quick"
        );
        presets::update(&db.data_dir(), Change::Clear, |_| Ok(())).unwrap();
        assert!(catalog(&cfg, &db, None).unwrap()["active"].is_null());
        assert!(
            post(json!({"action":"remove","name":"test"})).unwrap()["presets"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    #[tokio::test]
    async fn native_presets_require_the_owner_on_read_and_write() {
        let mut cfg = EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let cfg = Arc::new(cfg);
        let state = LocalState {
            provider: Arc::new(RealLocalProvider::new(cfg.clone())),
            cfg,
            db: None,
        };
        for request in [None, Some(Bytes::from_static(b"{}"))] {
            assert_eq!(
                run(state.clone(), HeaderMap::new(), request).await.status(),
                StatusCode::FORBIDDEN
            );
        }
    }
}

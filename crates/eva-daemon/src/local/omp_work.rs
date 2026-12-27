//! A named preset belongs to OMP Work. It cannot change a Chat account,
//! replace a project profile, or supply credentials to a different agent.
use super::*;
use eva_local::presets::{omp_model, OmpCapabilities};
use eva_local::LocalError;

pub(super) const KEY: &str = "work.omp_preset";
const UNAVAILABLE: &str = "Choose an available OMP preset in Models, or clear the Work preference.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    expected: String,
    preset: String,
}

pub(crate) fn saved(db: &EvaDb) -> Result<String, LocalError> {
    let conn = db.open_conn().map_err(LocalError::Conflict)?;
    shared::read_setting(&conn, KEY)
}

pub(crate) fn valid_name(name: &str) -> bool {
    name.len() <= 96
        && name.trim() == name
        && !name.eq_ignore_ascii_case("default")
        && name.starts_with(char::is_alphanumeric)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "._- ".contains(c))
}

/// A direct OMP model selector (`provider/model` or `provider/model:thinking`),
/// validated against models reported by `omp models --json`.
pub(crate) fn valid_model_selector(selector: &str) -> bool {
    let trimmed = selector.trim();
    if trimmed.is_empty()
        || trimmed != selector
        || trimmed.len() > 160
        || !trimmed.contains('/')
        || trimmed.starts_with('-')
        || trimmed.contains("://")
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    trimmed.starts_with(char::is_alphanumeric)
        && trimmed
            .chars()
            .all(|c| c.is_alphanumeric() || "/._-:~@".contains(c))
}

fn selector_matches_discovered_model(
    selector: &str,
    models: &[eva_local::presets::OmpAvailableModel],
) -> bool {
    valid_model_selector(selector) && omp_model(selector, models).is_some()
}

pub(crate) fn catalog(bin: &std::path::Path) -> OmpCapabilities {
    let path = eva_local::presets::default_omp_config_path();
    eva_local::presets::probe_omp_capabilities_cached(Some(bin), path.as_deref(), false)
}

/// A model chosen by its own ID that OMP does not list.
pub(crate) const MODEL_UNLISTED: &str = "Choose a model listed in OMP.";
/// A preset that is not, or no longer, in OMP's settings.
pub(crate) const PRESET_UNLISTED: &str = "Choose a saved OMP preset on this computer.";

/// Return the requested CLI argument (including effort) and the exact ID that
/// OMP must report over RPC. A saved name alone does not guarantee a route.
pub(crate) fn checked_selection<'a>(
    name: &'a str,
    caps: &'a OmpCapabilities,
) -> Result<(&'a str, &'a str), &'static str> {
    if valid_model_selector(name) {
        let model = omp_model(name, &caps.models).ok_or(MODEL_UNLISTED)?;
        return Ok((name, &model.selector));
    }
    let mut matching = caps.presets.iter().filter(|p| p.name == name);
    let preset = matching.next().filter(|_| valid_name(name) && matching.next().is_none())
        .ok_or(PRESET_UNLISTED)?;
    let model = caps.preset_model(preset)?;
    let argument = preset.default_model.as_deref().filter(|s| valid_model_selector(s))
        .ok_or("Choose a primary model in OMP.")?;
    Ok((argument, &model.selector))
}

fn discovered() -> Vec<eva_local::presets::OmpPreset> {
    let path = eva_local::presets::default_omp_config_path();
    // Reuse the metadata-only parser. Never start an agent from a settings write.
    eva_local::presets::probe_omp_capabilities(None, path.as_deref()).presets
}

fn discovered_models() -> Vec<eva_local::presets::OmpAvailableModel> {
    let env = crate::route::BinEnv::from_process();
    let bin = crate::freehand_chat::resolve_cli_bin(&env, "omp");
    eva_local::presets::probe_omp_models(bin.as_deref(), false)
}

/// Returns `true` when `name` matches a unique named preset in OMP's `config.yml`.
pub(crate) fn listed_preset(name: &str) -> bool {
    valid_name(name) && discovered().iter().filter(|p| p.name == name).count() == 1
}

pub(crate) fn listed(name: &str) -> bool {
    listed_preset(name) || selector_matches_discovered_model(name, &discovered_models())
}

#[cfg(test)]
fn store(
    db: &EvaDb,
    actor: &str,
    change: Change,
    presets: &[eva_local::presets::OmpPreset],
) -> Result<Value, LocalError> {
    let models = eva_local::presets::parse_omp_models_json(
        r#"[{"provider":"google-vertex","id":"gemini-4-neon"}]"#,
    );
    store_with_models(db, actor, change, presets, &models)
}

fn store_with_models(
    db: &EvaDb,
    actor: &str,
    change: Change,
    presets: &[eva_local::presets::OmpPreset],
    models: &[eva_local::presets::OmpAvailableModel],
) -> Result<Value, LocalError> {
    let name = &change.preset;
    let mut conn = db.open_conn().map_err(LocalError::Conflict)?;
    let tx = shared::begin_edit(&mut conn)?;
    if shared::read_setting::<String>(&tx, KEY)? != change.expected {
        return Err(LocalError::Conflict(
            "The Work preset changed. Refresh Models.".into(),
        ));
    }
    let mut matching = presets.iter().filter(|p| p.name == *name);
    let valid_preset = valid_name(name)
        && matching.next().is_some_and(|p| p.checked_model(models).is_ok())
        && matching.next().is_none();
    let valid_model = selector_matches_discovered_model(name, models);
    if !name.is_empty()
        && ((!valid_preset && !valid_model)
            || shared::all(&tx)?
                .iter()
                .any(|p| shared_provider_preset_id(p) == *name))
    {
        return Err(LocalError::BadRequest(UNAVAILABLE.into()));
    }
    shared::write_setting(&tx, KEY, name, actor)?;
    super::menu::release_work(&tx, Some("omp"), actor)?;
    tx.commit().map_err(shared::conflict)?;
    db.append_audit(
        actor,
        "omp_work_preset",
        if name.is_empty() { "cleared" } else { "set" },
    );
    Ok(json!({"omp_work_preset":name}))
}

pub(super) async fn save(
    State(state): State<LocalState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let actor = match owner(&state.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(db) = state.db.clone() else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            "Model settings unavailable.",
        );
    };
    let Some(change) = serde_json::from_slice::<Change>(&body)
        .ok()
        .filter(|change| {
            body.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'{')
                && (change.preset.is_empty()
                    || valid_name(&change.preset)
                    || valid_model_selector(&change.preset))
        })
    else {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Select an OMP Work preset or model.",
        );
    };
    match tokio::task::spawn_blocking(move || {
        let presets = if change.preset.is_empty() || change.preset.contains('/') {
            Vec::new()
        } else {
            discovered()
        };
        let models = if !change.preset.is_empty() {
            discovered_models()
        } else {
            Vec::new()
        };
        store_with_models(&db, &actor, change, &presets, &models)
    })
    .await
    {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Could not save the OMP Work preset.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omp_work_preset_only_accepts_unique_names_and_rejects_stale_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("eva.db");
        let db = EvaDb::open(file.clone()).unwrap();
        let presets = eva_local::presets::parse_omp_presets(
            "modelPresets:\n  vertex-demo:\n    modelRoles:\n      default: google-vertex/gemini-4-neon\n",
        );
        let change = |expected: &str, preset: &str| Change {
            expected: expected.to_owned(),
            preset: preset.to_owned(),
        };
        assert_eq!(saved(&db).unwrap(), "");
        for name in [
            "missing",
            "google-vertex/gemini",
            "--flag",
            "default",
            "vertex-demo ",
        ] {
            assert!(store(&db, "test", change("", name), &presets).is_err());
        }
        let duplicate = [presets[0].clone(), presets[0].clone()];
        assert!(store(&db, "test", change("", "vertex-demo"), &duplicate).is_err());
        let work = json!({"work":{"route":{"engine":"omp", "work":{"harness":"omp", "preset":"demo/one"}}}});
        shared::write_setting(&db.open_conn().unwrap(), "model_menu.defaults", &work, "test").unwrap();
        store(&db, "test", change("", "vertex-demo"), &presets).unwrap();
        assert!(menu::work_default(&db).is_none(), "the newer choice for OMP did not count");
        let reopened = EvaDb::open(file).unwrap();
        assert_eq!(saved(&reopened).unwrap(), "vertex-demo");
        assert!(matches!(
            store(&db, "test", change("", ""), &[]),
            Err(LocalError::Conflict(_))
        ));
        assert!(read_harness_defaults_map(&db).unwrap().is_empty());
        assert!(read_default_provider_id(&db).is_none());
        store(&reopened, "test", change("vertex-demo", ""), &[]).unwrap();
        assert!(saved(&db).unwrap().is_empty());

        // Direct model selectors (with optional :thinking suffix) are accepted when listed by omp models.
        let discovered_models = vec![eva_local::presets::OmpAvailableModel {
            provider: "google-vertex".into(),
            id: "gemini-4-neon".into(),
            model: "gemini-4-neon".into(),
            selector: "google-vertex/gemini-4-neon".into(),
            name: "Gemini 4 Neon".into(),
            reasoning: true,
            thinking: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
        }];
        store_with_models(
            &reopened,
            "test",
            change("", "google-vertex/gemini-4-neon:xhigh"),
            &presets,
            &discovered_models,
        )
        .unwrap();
        assert_eq!(saved(&reopened).unwrap(), "google-vertex/gemini-4-neon:xhigh");
        assert!(store_with_models(
            &reopened,
            "test",
            change("google-vertex/gemini-4-neon:xhigh", "google-vertex/unknown"),
            &presets,
            &discovered_models,
        )
        .is_err());
        store_with_models(
            &reopened,
            "test",
            change("google-vertex/gemini-4-neon:xhigh", ""),
            &presets,
            &discovered_models,
        )
        .unwrap();
        assert!(saved(&reopened).unwrap().is_empty());

        let mut record =
            new_openrouter_sign_in("Example".into(), "vertex-demo".into(), String::new());
        record.provider = "openai".into();
        shared::write_setting(
            &db.open_conn().unwrap(),
            MODEL_ROUTER_PROVIDERS_KEY,
            &[record],
            "test",
        )
        .unwrap();
        assert!(store(&db, "test", change("", "vertex-demo"), &presets).is_err());
    }
}

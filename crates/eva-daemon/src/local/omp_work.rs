//! A named preset belongs to OMP Work. It cannot change a Chat account,
//! replace a project profile, or supply credentials to a different agent.
use super::*;
use eva_local::LocalError;

const KEY: &str = "work.omp_preset";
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

fn valid_name(name: &str) -> bool {
    name.len() <= 96
        && name.trim() == name
        && !name.eq_ignore_ascii_case("default")
        && name.starts_with(char::is_alphanumeric)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "._- ".contains(c))
}

fn discovered() -> Vec<eva_local::presets::OmpPreset> {
    let path = eva_local::presets::default_omp_config_path();
    // Reuse the metadata-only parser. Never start an agent from a settings write.
    eva_local::presets::probe_omp_capabilities(None, path.as_deref()).presets
}

pub(crate) fn listed(name: &str) -> bool {
    valid_name(name) && discovered().iter().filter(|p| p.name == name).count() == 1
}

fn store(
    db: &EvaDb,
    actor: &str,
    change: Change,
    presets: &[eva_local::presets::OmpPreset],
) -> Result<Value, LocalError> {
    let name = &change.preset;
    let mut conn = db.open_conn().map_err(LocalError::Conflict)?;
    let tx = shared::begin_edit(&mut conn)?;
    if shared::read_setting::<String>(&tx, KEY)? != change.expected {
        return Err(LocalError::Conflict(
            "The Work preset changed. Refresh Models.".into(),
        ));
    }
    if !name.is_empty()
        && (!valid_name(name)
            || presets.iter().filter(|p| p.name == *name).count() != 1
            || shared::read_setting::<Vec<SharedProviderRecord>>(&tx, MODEL_ROUTER_PROVIDERS_KEY)?
                .iter()
                .any(|p| shared_provider_preset_id(p) == *name))
    {
        return Err(LocalError::BadRequest(UNAVAILABLE.into()));
    }
    shared::write_setting(&tx, KEY, name, actor)?;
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
                && (change.preset.is_empty() || valid_name(&change.preset))
        })
    else {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Select an OMP Work preset.",
        );
    };
    match tokio::task::spawn_blocking(move || {
        let presets = if change.preset.is_empty() {
            Vec::new()
        } else {
            discovered()
        };
        store(&db, &actor, change, &presets)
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
        store(&db, "test", change("", "vertex-demo"), &presets).unwrap();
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

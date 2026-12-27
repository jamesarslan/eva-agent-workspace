//! Key entry and delegated OpenRouter authorization create the same kind of
//! connection. Keep names, routing and account metadata in one transaction.
use super::*;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};

pub(in crate::local) fn conflict(_: rusqlite::Error) -> LocalError {
    LocalError::Conflict("Could not update model settings. Refresh and try again.".into())
}

pub(in crate::local) fn begin_edit(conn: &mut Connection) -> Result<Transaction<'_>, LocalError> {
    conn.transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(conflict)
}

fn setting(conn: &Connection, key: &str) -> Result<Option<String>, LocalError> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
        r.get(0)
    })
    .optional()
    .map_err(conflict)
}

pub(in crate::local) fn read_setting<T: serde::de::DeserializeOwned + Default>(
    conn: &Connection,
    key: &str,
) -> Result<T, LocalError> {
    match setting(conn, key)? {
        Some(text) if !text.trim().is_empty() => serde_json::from_str(&text).map_err(|_| {
            LocalError::Conflict("The saved model settings could not be read.".into())
        }),
        _ => Ok(T::default()),
    }
}

fn put(conn: &Connection, key: &str, value: &str, actor: &str) -> Result<(), LocalError> {
    conn.execute(
        "INSERT INTO settings(key, value, updated_at, updated_by) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at, updated_by = excluded.updated_by",
        rusqlite::params![key, value, now_iso(), actor],
    ).map_err(conflict)?;
    Ok(())
}

pub(in crate::local) fn write_setting<T: Serialize + ?Sized>(
    conn: &Connection,
    key: &str,
    value: &T,
    actor: &str,
) -> Result<(), LocalError> {
    let raw = serde_json::to_string(value)
        .map_err(|_| LocalError::Conflict("Could not save model settings.".into()))?;
    put(conn, key, &raw, actor)
}

pub(crate) fn new_openrouter_sign_in(
    label: String,
    model: String,
    reasoning_effort: String,
) -> SharedProviderRecord {
    let id = format!(
        "{}-{}",
        sanitize_provider_slug(&label),
        Uuid::new_v4().simple()
    );
    SharedProviderRecord {
        account_id: None,
        vault_slot: format!("lane:{id}"),
        id,
        label,
        model,
        reasoning_effort,
        provider: "openrouter".into(),
        base_url: crate::model_connections::ENDPOINT.into(),
        enabled: true,
        keyless: false,
        created_at: now_iso(),
    }
}

/// Only choices affected by selecting a shared account. Ignore unrelated
/// account additions, project pins and historical entries for other machines.
#[derive(PartialEq, Eq, Serialize)]
pub(crate) struct DefaultsRevision(String);

impl DefaultsRevision {
    // Older clients omit the field. A malformed or null revision must not
    // silently downgrade a reviewed request to an unconditional update.
    pub(crate) fn parse<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Self>, D::Error> {
        let value = String::deserialize(d)?;
        if value.len() != 64 || !value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(serde::de::Error::custom("Invalid model defaults revision"));
        }
        Ok(Some(Self(value)))
    }

    pub(crate) fn read(conn: &Connection) -> Result<(Self, bool), LocalError> {
        let tx = conn.unchecked_transaction().map_err(conflict)?;
        Self::current(&tx)
    }

    fn current(tx: &Transaction<'_>) -> Result<(Self, bool), LocalError> {
        let mut defaults: HarnessDefaults = read_setting(tx, HARNESS_DEFAULTS_KEY)?;
        let mut local = defaults.remove("local").unwrap_or_default();
        local.retain(|name, _| SHARED_HARNESSES.contains(&name.as_str()));
        let preferred: Option<(String, String)> = tx
            .query_row("SELECT id, model FROM agent_choices WHERE preferred=1", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()
            .map_err(conflict)?;
        let reviewed = (
            setting(tx, MODEL_ROUTER_DEFAULT_PROVIDER_KEY)?,
            setting(tx, crate::model_order::SETTING_KEY)?,
            preferred,
            &local,
        );
        let bytes = serde_json::to_vec(&reviewed)
            .map_err(|_| LocalError::Conflict("Could not read model choices.".into()))?;
        Ok((Self(format!("{:x}", Sha256::digest(bytes))), !local.is_empty()))
    }
}

fn select(
    tx: &Transaction<'_>,
    rec: &SharedProviderRecord,
    actor: &str,
    apply: bool,
) -> Result<(), LocalError> {
    if apply {
        let mut map: HarnessDefaults = read_setting(tx, HARNESS_DEFAULTS_KEY)?;
        let local = map.entry("local".into()).or_default();
        for harness in SHARED_HARNESSES {
            local.insert((*harness).into(), rec.defaults_for(harness));
        }
        write_setting(tx, HARNESS_DEFAULTS_KEY, &map, actor)?;
        crate::local::menu::release_work(tx, None, actor)?;
    }
    tx.execute("UPDATE agent_choices SET preferred=0 WHERE preferred=1", [])
        .map_err(conflict)?;
    put(tx, MODEL_ROUTER_DEFAULT_PROVIDER_KEY, &rec.id, actor)
}

pub(in crate::local) fn set_provider_default(
    db: &EvaDb,
    rec: &SharedProviderRecord,
    actor: &str,
    apply: bool,
    expected_preferred: Option<&str>,
) -> Result<(), LocalError> {
    let mut conn = db.open_conn().map_err(LocalError::Conflict)?;
    let tx = begin_edit(&mut conn)?;
    if let Some(expected) = expected_preferred {
        check_preferred(&tx, None, (!expected.is_empty()).then_some(expected))?;
    }
    let current = if crate::model_connections::managed_id(&rec.id) && rec.connection_id() == rec.id
    {
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM model_connections WHERE id=?1)",
            [&rec.id],
            |r| r.get(0),
        )
        .map_err(conflict)?
    } else {
        super::models::all(&tx)?.contains(rec)
    };
    if !current || !rec.supported() {
        return Err(LocalError::BadRequest(
            "Check the provider and model in Models.".into(),
        ));
    }
    select(&tx, rec, actor, apply)?;
    tx.commit().map_err(conflict)
}

// A choice reviewed in another tab must not replace a newer sign-in.
pub(in crate::local) fn check_preferred(
    tx: &Transaction<'_>,
    agent: Option<&str>,
    expected: Option<&str>,
) -> Result<(), LocalError> {
    let current: Option<String> = tx.query_row(
        "SELECT c.id FROM agent_choices c JOIN agent_profiles p ON p.id=c.id
         WHERE c.preferred=1 AND (?1 IS NULL OR p.agent=?1)", [agent], |r| r.get(0),
    ).optional().map_err(conflict)?;
    if current.as_deref() != expected {
        return Err(LocalError::Conflict(
            "Review the preferred sign-in in Models before replacing it.".into(),
        ));
    }
    Ok(())
}

/// Choosing a native lane replaces the global account. A different account
/// chosen for one agent, a project profile and a remote host are independent.
pub(in crate::local) fn prefer_lane(db: &EvaDb, actor: &str) -> Result<(), LocalError> {
    let mut conn = db.open_conn().map_err(LocalError::Conflict)?;
    let tx = begin_edit(&mut conn)?;
    clear_shared_default(&tx, None, actor)?;
    crate::local::menu::release_work(&tx, None, actor)?;
    tx.execute("UPDATE agent_choices SET preferred=0 WHERE preferred=1", [])
        .map_err(conflict)?;
    tx.commit().map_err(conflict)
}

/// Clear the previous global API account and local defaults following it.
/// A named sign-in also replaces that agent's own API override. Keep distinct
/// choices for other agents and leave remote machines and presets alone.
pub(crate) fn clear_shared_default(
    tx: &Transaction<'_>,
    agent: Option<&str>,
    actor: &str,
) -> Result<(), LocalError> {
    let global = setting(tx, MODEL_ROUTER_DEFAULT_PROVIDER_KEY)?.filter(|id| !id.is_empty());
    if global.is_none() && agent.is_none() {
        return Ok(());
    }
    let mut map: HarnessDefaults = read_setting(tx, HARNESS_DEFAULTS_KEY)?;
    if let Some(local) = map.get_mut("local") {
        let before = local.len();
        local.retain(|harness, entry| {
            let id = entry.default_account_id.as_str();
            let follows_global = global.as_deref().is_some_and(|g| {
                id == g || id.strip_prefix("shared:") == Some(g)
            });
            let replaced = agent == Some(harness.as_str())
                && (id.starts_with("shared:") || crate::model_connections::managed_id(id)
                    || entry.unsupported_freehand_choice(harness).is_some());
            !follows_global && !replaced
        });
        if local.len() != before {
            write_setting(tx, HARNESS_DEFAULTS_KEY, &map, actor)?;
        }
    }
    tx.execute("DELETE FROM settings WHERE key=?1", [MODEL_ROUTER_DEFAULT_PROVIDER_KEY])
        .map_err(conflict)?;
    Ok(())
}

pub(in crate::local) fn remove_default(
    tx: &Transaction<'_>,
    target: Option<&SharedProviderRecord>,
    actor: &str,
) -> Result<(), LocalError> {
    let mut map: HarnessDefaults = read_setting(tx, HARNESS_DEFAULTS_KEY)?;
    if let Some(local) = map.get_mut("local") {
        local.retain(|_, entry| {
            let id = &entry.default_account_id;
            if let Some(rec) = target {
                id != &rec.connection_id()
                    && !(rec.account_id.is_none()
                        && id.is_empty()
                        && entry.default_model == shared_provider_preset_id(rec)
                        && entry.default_preset == entry.default_model)
            } else {
                !id.starts_with("shared:") && !crate::model_connections::managed_id(id)
            }
        });
        write_setting(tx, HARNESS_DEFAULTS_KEY, &map, actor)?;
    }
    tx.execute(
        "DELETE FROM settings WHERE key=?1 AND (?2 IS NULL OR value=?2)",
        rusqlite::params![MODEL_ROUTER_DEFAULT_PROVIDER_KEY, target.map(|p| &p.id)],
    )
    .map_err(conflict)?;
    Ok(())
}

// SQLite NOCASE handles ASCII only. Use the same comparison before login
// and again under the write lock, including names from the free-account form.
pub(crate) fn unique_connection_name(conn: &Connection, label: &str) -> Result<bool, LocalError> {
    unique_label(conn, label, &super::models::all(conn)?)
}

pub(in crate::local) fn unique_label(conn: &Connection, label: &str, providers: &[SharedProviderRecord]) -> Result<bool, LocalError> {
    let folded = label.to_lowercase();
    if providers.iter().any(|r| r.label.to_lowercase() == folded) {
        return Ok(false);
    }
    let mut list = conn
        .prepare("SELECT label FROM model_connections")
        .map_err(conflict)?;
    let names = list
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(conflict)?;
    for item in names {
        if item.map_err(conflict)?.to_lowercase() == folded {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn save_reviewed_provider(
    db: &EvaDb,
    actor: &str,
    rec: &SharedProviderRecord,
    key: &str,
    set_default: bool,
    apply: bool,
    expected: Option<&DefaultsRevision>,
) -> Result<bool, LocalError> {
    if rec.account_id.is_some()
        || !rec.supported()
        || !rec.stored_slot_valid()
        || rec.key_in_vault() == key.is_empty()
        || crate::model_connections::account_name(&rec.label).is_err()
        || (!key.is_empty()
            && [&rec.label, &rec.model, &rec.base_url, &rec.reasoning_effort]
                .iter()
                .any(|v| v.contains(key)))
    {
        return Err(LocalError::BadRequest(
            "Check the model and account details.".into(),
        ));
    }
    if rec.eva_local() && rec.resolve_key(db).is_none() {
        return Err(LocalError::Conflict("Start this model in Local before adding it.".into()));
    }
    if let Some(variable) = rec.key_variable().filter(|_| !rec.key_present()) {
        return Err(LocalError::Conflict(format!(
            "{variable} is not set where Eva runs. Set it, restart Eva and try again."
        )));
    }
    let mut conn = db.open_conn().map_err(LocalError::Conflict)?;
    let tx = begin_edit(&mut conn)?;
    let mut providers: Vec<SharedProviderRecord> = read_setting(&tx, MODEL_ROUTER_PROVIDERS_KEY)?;
    if rec.eva_local() && providers.iter().any(|p| p.eva_local()
        && p.base_url == rec.base_url && p.model == rec.model) {
        return Err(LocalError::Conflict("This local model is already connected.".into()));
    }
    if providers.iter().any(|p| p.id == rec.id) || !unique_connection_name(&tx, &rec.label)? {
        return Err(LocalError::Conflict(
            "Choose a different name for this connection.".into(),
        ));
    }
    // Under the same lock as select(), save a newly approved account even if
    // another tab picked a different default while the form was open.
    let selected = match expected {
        Some(revision) if set_default => *revision == DefaultsRevision::current(&tx)?.0,
        _ => set_default,
    };
    providers.insert(0, rec.clone());
    write_setting(&tx, MODEL_ROUTER_PROVIDERS_KEY, &providers, actor)?;
    if selected {
        select(&tx, rec, actor, apply)?;
    }
    // Never hold the write lock during a request to an external provider.
    // The slot includes a fresh UUID. On commit failure erase that slot only.
    let vault = rec.key_in_vault().then(|| provider_vault(db, false));
    if let Some(v) = &vault {
        v.put(eva_plugins::VAULT_SERVICE, &rec.vault_slot, key)
            .map_err(|_| LocalError::Conflict("Could not save this key to the vault.".into()))?;
    }
    if let Err(e) = tx.commit() {
        if let Some(v) = vault {
            let _ = v.delete(eva_plugins::VAULT_SERVICE, &rec.vault_slot);
        }
        return Err(conflict(e));
    }
    db.append_audit(
        actor,
        "model_router_provider_added",
        &format!("id={} provider={}", rec.id, rec.provider),
    );
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_reviewed_saves_keep_both_connections_and_select_only_one() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let start = std::sync::Barrier::new(2);
        let (initial, _) = DefaultsRevision::read(&db.open_conn().unwrap()).unwrap();
        let selected = std::thread::scope(|scope| {
            let (db, start, initial) = (&db, &start, &initial);
            let saves = ["Studio", "Test"].map(|name| {
                scope.spawn(move || {
                    let rec = new_openrouter_sign_in(name.into(), "demo/fast".into(), "low".into());
                    start.wait();
                    let chosen = save_reviewed_provider(
                        db, "owner", &rec, "fake-value", true, true, Some(initial),
                    ).unwrap();
                    chosen.then_some(rec.id)
                })
            });
            saves.into_iter().filter_map(|s| s.join().unwrap()).collect::<Vec<_>>()
        });
        assert_eq!(list_shared_providers(&db).len(), 2);
        assert_eq!(selected.len(), 1);
        assert_eq!(read_default_provider_id(&db).as_ref(), selected.first());
        for agent in SHARED_HARNESSES {
            assert_eq!(provider_default(&db, agent).unwrap().id, selected[0]);
        }
    }

    #[test]
    fn defaults_revision_tracks_local_lanes_and_preferred_models_only() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let conn = db.open_conn().unwrap();
        let revision = || DefaultsRevision::read(&conn).unwrap().0;
        let initial = revision();
        put(&conn, HARNESS_DEFAULTS_KEY, r#"{"paired":{"omp":{"default_preset":"default"}}}"#, "owner").unwrap();
        assert!(revision() == initial);
        put(&conn, crate::model_order::SETTING_KEY, r#"{"order":["demo"]}"#, "owner").unwrap();
        let lane = revision();
        assert!(lane != initial);
        conn.execute("INSERT INTO agent_choices(id,model,preferred) VALUES('sample','small',1)", []).unwrap();
        let profile = revision();
        assert!(profile != lane);
        conn.execute("UPDATE agent_choices SET model='large' WHERE id='sample'", []).unwrap();
        assert!(revision() != profile);
    }

    #[test]
    fn concurrent_account_saves_preserve_both_providers_and_reject_case_variants() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let shared = std::sync::Arc::new(std::sync::Barrier::new(4));
        let tasks: Vec<_> = ["Demo", "West", "Öppen", "öppen"]
            .map(|name| {
                let db = db.clone();
                let start = shared.clone();
                std::thread::spawn(move || {
                    let rec = new_openrouter_sign_in(name.into(), "demo/fast".into(), "low".into());
                    start.wait();
                    save_shared_provider(&db, "owner", &rec, "fake-value", false, false).is_ok()
                })
            })
            .into_iter()
            .collect();
        let results: Vec<_> = tasks.into_iter().map(|t| t.join().unwrap()).collect();
        assert!(results[0] && results[1] && results[2] != results[3]);
        assert_eq!(list_shared_providers(&db).len(), 3);
        assert!(read_default_provider_id(&db).is_none());
    }

    #[test]
    fn aborted_provider_save_leaves_no_entry_or_default() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let conn = db.open_conn().unwrap();
        // Simulate an interrupted write to another setting. Reject the entire
        // change instead of resetting any choice to an empty default.
        put(&conn, HARNESS_DEFAULTS_KEY, "[", "owner").unwrap();
        let rec = new_openrouter_sign_in("Studio".into(), "demo/fast".into(), "low".into());
        assert!(save_shared_provider(&db, "owner", &rec, "fake-value", true, true).is_err());
        assert!(list_shared_providers(&db).is_empty());
        assert!(read_default_provider_id(&db).is_none());
        assert_eq!(
            setting(&conn, HARNESS_DEFAULTS_KEY).unwrap().as_deref(),
            Some("[")
        );
        assert!(!provider_vault(&db, false)
            .has(eva_plugins::VAULT_SERVICE, &rec.vault_slot)
            .unwrap());
    }
}

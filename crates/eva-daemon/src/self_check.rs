//! What Eva can say about her own setup, and the repairs she can run on it.
//!
//! The web interface and the chat tool `check_eva` both use this, so they show the same checks
//! and run the same repairs as `eva doctor`.

use std::path::Path;

use eva_doctor::repair::group_of;
use eva_doctor::{DiskFiles, Outcome, RealEnv, Repair, Row, Status, LAST_GOOD_SETTINGS_FILE};
use eva_local::{DoctorReport, LocalError};
use sha2::{Digest, Sha256};

use crate::config::{load_secret, EvaConfig, SETTINGS_FILE};
use crate::router::{probe_all_for_config, EndpointHealth, Lane, LaneKind};
use crate::settings_health::{settings_check, SettingsState};

fn doctor_env(data_dir: &Path) -> RealEnv {
    RealEnv::new().at(data_dir.to_path_buf()).with_settings_reader(settings_check)
}

/// All checks of this computer, followed by one row for each model Eva may use. `fresh` is the
/// person's own "Check again": it also looks in the credential vault for keys that were missing.
pub(crate) fn report(cfg: &EvaConfig, data_dir: &Path, fresh: bool) -> Result<DoctorReport, LocalError> {
    report_with(cfg, data_dir, fresh, |model| model)
}

/// The same report for a chat model. That model can run at another company, so the addresses of
/// the owner's model servers and the name of the Google project stay out of it.
pub(crate) fn report_for_chat(cfg: &EvaConfig, data_dir: &Path) -> Result<DoctorReport, LocalError> {
    let names = model_names_for_chat(cfg);
    report_with(cfg, data_dir, false, |model| without_addresses(model, &names))
}

fn without_addresses(model: EndpointHealth, names: &[(String, String, bool)]) -> EndpointHealth {
    let name = names.iter().find(|(id, ..)| *id == model.tier).map_or(&model.tier, |(_, name, _)| name);
    let mut next_step = model.next_step_without_address();
    if model.enabled && !model.reachable && model.base_url.starts_with("http") {
        next_step.push_str(" Which address Eva asks, and how to change it: [Models](#/models). You are not shown it.");
    }
    EndpointHealth { label: name.clone(), next_step, ..model }
}

/// Id, name and on/off of each model in the order Eva asks them, without the Google project.
pub(crate) fn model_names_for_chat(cfg: &EvaConfig) -> Vec<(String, String, bool)> {
    let lanes = cfg.effective_lanes();
    let name = |lane: &Lane| {
        let name = lane.display_label(&lane.id);
        match &lane.kind {
            LaneKind::Vertex { project_id, .. } if !project_id.trim().is_empty() => {
                name.replace(project_id.trim(), "Google project")
            }
            _ => name.to_string(),
        }
    };
    lanes.iter().map(|lane| (lane.id.clone(), name(lane), lane.enabled)).collect()
}

fn report_with(
    cfg: &EvaConfig,
    data_dir: &Path,
    fresh: bool,
    describe: impl Fn(EndpointHealth) -> EndpointHealth,
) -> Result<DoctorReport, LocalError> {
    let mut report = eva_local::default_cache().doctor_with(&doctor_env(data_dir), fresh)?;
    look_again_for_keys(cfg, fresh);
    // The model rows ask the same servers with their keys, so they replace the simpler look.
    report.rows.retain(|row| group_of(&row.id) != Some("local-model"));
    let models: Vec<EndpointHealth> = probe_all_for_config(cfg).into_iter().map(describe).collect();
    let first_google = first_google_signin_lane(cfg, data_dir);
    report.rows.extend(crate::local::small_browser::row(data_dir));
    report.rows.extend(model_rows(&models, first_google.as_ref()));
    if cfg.settings_watch.report().state == SettingsState::RestartNeeded {
        ask_for_a_restart(&mut report.rows);
    }
    report.counts = eva_doctor::counts(&report.rows);
    Ok(report)
}

/// The file itself is fine, so only the running Eva knows that she still uses other settings.
fn ask_for_a_restart(rows: &mut [Row]) {
    if let Some(row) = rows.iter_mut().find(|row| row.id == "settings-file" && row.status != Status::Fail) {
        row.status = Status::Warn;
        row.detail = "The settings file can be read again, but Eva still runs with the last settings that worked.".into();
        row.fix = "Run `eva service restart`, or stop Eva and start her again if you started her by hand.".into();
    }
}

/// Pick up model keys that were added or changed since the start.
pub(crate) fn look_again_for_keys(cfg: &EvaConfig, ask_vault: bool) {
    let vault = eva_plugins::PatientVault::for_dir(crate::config::default_data_dir(), crate::vertex_accounts::PAGE_PATIENCE);
    let vault: Option<&dyn eva_plugins::Vault> = if ask_vault { Some(&vault) } else { None };
    for id in cfg.recheck_lane_keys(load_secret, vault) {
        eprintln!("Eva found the key for model '{id}' and uses it from now on.");
    }
}

/// If the default model of Chat or Work needs Google sign-in and no enabled API key stands in
/// for the same model, returns `(lane_id, readable_model_name)`.
fn first_google_signin_lane(cfg: &EvaConfig, data_dir: &Path) -> Option<(String, String)> {
    let ready = cfg.ready_lanes();
    let choice = cfg.lane_choice.get();
    let may_retry = !choice.as_ref().is_some_and(|c| c.takes_over == Some(false));
    let mut key_lanes: Vec<Lane> = ready
        .iter()
        .filter(|l| may_retry && l.enabled && l.kind.has_google_key())
        .cloned()
        .collect();
    let db_path = data_dir.join("eva.db");
    let mut first_id: Option<String> = None;
    let mut api_default_pinned = false;
    if db_path.is_file() {
        if let Ok(conn) = rusqlite::Connection::open_with_flags(
            &db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) {
            let setting = |key: &str| -> Option<String> {
                conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).ok()
            };
            let mut follows_order = false;
            if let Some(raw) = setting("harness.defaults") {
                if let Ok(map) = serde_json::from_str::<serde_json::Value>(&raw) {
                    let eva = &map["local"]["eva"];
                    if eva["default_account_id"].as_str().is_some_and(|s| !s.is_empty()) {
                        api_default_pinned = true;
                    } else if eva["default_preset"] == "default" {
                        follows_order = true;
                    } else if let Some(id) = eva["default_preset"].as_str().and_then(|s| s.strip_prefix("lane:")) {
                        first_id = Some(id.to_string());
                    }
                }
            }
            if first_id.is_none() && !follows_order && setting("model_router.default_provider").is_some_and(|s| !s.trim().is_empty()) {
                api_default_pinned = true;
            }
            if let Some(key) = cfg.google_key().filter(|_| may_retry) {
                if let Ok(mut stmt) = conn.prepare("SELECT id, model FROM vertex_targets WHERE project = ''") {
                    if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
                        for (id, model) in rows.flatten() {
                            if choice.as_ref().is_some_and(|c| c.off.contains(&id)) {
                                continue;
                            }
                            key_lanes.push(Lane {
                                id,
                                label: model.clone(),
                                enabled: true,
                                kind: LaneKind::Vertex {
                                    project_id: String::new(),
                                    location: "global".into(),
                                    model,
                                    fast_model: String::new(),
                                    api_key: Some(key.clone()),
                                    credentials_file: None,
                                },
                                purposes: Vec::new(),
                                limits: Default::default(),
                                read_only: false,
                            });
                        }
                    }
                }
            }
        }
    }
    if api_default_pinned {
        return None;
    }
    if first_id.is_none() && cfg.effective_chat_engine() == crate::config::ChatEngine::Harness {
        if let Some(preset) = eva_helpers::presets::selected(data_dir, None).ok()? {
            first_id = Some(preset.primary);
            key_lanes.clear();
        }
    }
    let automatic;
    let first = match first_id.as_deref() {
        Some(id) => ready.iter().find(|l| l.id == id && crate::work_sessions::native_tool_lane(l)),
        None => {
            automatic = cfg.answering_lanes();
            automatic.iter().find(|l| crate::work_sessions::native_tool_lane(l))
        }
    }?;
    let LaneKind::Vertex { api_key: None, credentials_file: None, model, .. } = &first.kind else {
        return None;
    };
    if eva_turns::google_key::has_stand_in(first, crate::router::ModelPurpose::Reasoning, &key_lanes, &[]) {
        return None;
    }
    Some((first.id.clone(), eva_turns::google_key::readable_model_name(model)))
}

fn model_rows(models: &[EndpointHealth], first_google: Option<&(String, String)>) -> Vec<Row> {
    let mut rows: Vec<Row> = models
        .iter()
        .filter(|m| m.enabled)
        .map(|m| model_row(m, first_google))
        .collect();
    if rows.is_empty() {
        rows.push(Row::new(
            "models",
            "Models",
            Status::Warn,
            "No model is switched on, so Eva's own chat cannot answer.",
            "Add a model in Models.",
        ));
    }
    rows
}

fn model_row(model: &EndpointHealth, first_google: Option<&(String, String)>) -> Row {
    let id = format!("model-{}", model.tier);
    let name = if model.label.trim().is_empty() { &model.tier } else { &model.label };
    let title = format!("Model: {name}");
    if model.reachable {
        return Row::ok(id, title, "Ready.");
    }
    if model.needs_reauth {
        if let Some((_, model_name)) = first_google.filter(|(lane_id, _)| lane_id == &model.tier) {
            return Row::new(
                id,
                title,
                Status::Fail,
                format!(
                    "The Google sign-in on this computer is missing or has expired. {model_name}, the model that answers first, cannot work."
                ),
                model.next_step.clone(),
            );
        }
    }
    // The answer of Google's own command can name an account, so it is not repeated here.
    let detail = if model.needs_reauth {
        "The Google sign-in on this computer is missing or has expired."
    } else if model.base_url.starts_with("vertex://") && model.detail.contains("ERROR") {
        "Google's sign-in command failed."
    } else {
        &model.detail
    };
    Row::new(id, title, Status::Warn, sentence(detail), model.next_step.clone())
}

fn sentence(text: &str) -> String {
    let text = text.trim().trim_end_matches('.');
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => "It does not answer.".to_string(),
    }
}

/// Run one check now. `None` when there is no check with that name.
pub(crate) fn check_row(data_dir: &Path, id: &str) -> Option<Row> {
    let group = group_of(id)?;
    eva_doctor::run(&doctor_env(data_dir), Some(&[group]), false).ok()?.into_iter().find(|r| r.id == id)
}

/// Repair one check, or say what a repair would do. `None` when there is no check with that name.
/// `shown` is the repair as the person saw it. When it is another one by now, nothing is changed.
pub(crate) fn repair(cfg: &EvaConfig, data_dir: &Path, id: &str, shown: Option<String>, dry_run: bool) -> Option<Repair> {
    let mut row = check_row(data_dir, id)?;
    row.repair = shown.or(row.repair);
    let result = eva_doctor::repair(&doctor_env(data_dir), &DiskFiles, &row, dry_run);
    if matches!(result.outcome, Outcome::Repaired | Outcome::Failed) {
        eva_local::default_cache().invalidate_doctor();
        // Settle the notice in the web interface right away.
        cfg.settings_watch.report();
    }
    Some(result)
}

/// Changes when the files behind a repair change, so an approval covers only what was shown.
pub(crate) fn repair_fingerprint(data_dir: &Path, row: &Row) -> String {
    let mut hash = Sha256::new();
    hash.update(row.id.as_bytes());
    hash.update(row.repair.as_deref().unwrap_or_default().as_bytes());
    for name in [SETTINGS_FILE, LAST_GOOD_SETTINGS_FILE] {
        let path = data_dir.join(name);
        match std::fs::read(&path) {
            Ok(bytes) => {
                hash.update([1]);
                hash.update(Sha256::digest(bytes));
            }
            // A file that cannot be opened still has a size and a time of its last change.
            Err(e) => {
                hash.update([0]);
                let seen = std::fs::metadata(&path).map(|m| (m.len(), m.modified().ok()));
                hash.update(format!("{:?} {:?}", e.kind(), seen.ok()));
            }
        }
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn health(detail: &str) -> EndpointHealth {
        EndpointHealth {
            tier: "demo".into(),
            label: "Demo model".into(),
            base_url: "http://127.0.0.1:9000/v1".into(),
            model: "demo".into(),
            enabled: true,
            reachable: false,
            needs_reauth: false,
            detail: detail.into(),
            next_step: "Start it.".into(),
            available_models: Vec::new(),
        }
    }

    #[test]
    fn model_rows_say_what_is_wrong_and_hide_what_google_printed() {
        let down = health("not answering");
        let row = &model_rows(&[down.clone()], None)[0];
        assert_eq!((row.id.as_str(), row.status), ("model-demo", Status::Warn));
        assert_eq!((row.detail.as_str(), row.fix.as_str()), ("Not answering.", "Start it."));

        let expired = EndpointHealth {
            needs_reauth: true,
            detail: "ERROR: person@example.com needs to log in".into(),
            base_url: "vertex://demo/global".into(),
            ..down.clone()
        };
        let first_fail = &model_rows(&[expired.clone()], Some(&("demo".into(), "Gemini 4 Neon".into())))[0];
        assert_eq!(first_fail.status, Status::Fail);
        assert!(first_fail.detail.contains("Gemini 4 Neon, the model that answers first, cannot work."), "{first_fail:?}");

        let other = EndpointHealth { needs_reauth: false, ..expired.clone() };
        for google in [expired, other] {
            let row = &model_rows(&[google], None)[0];
            assert_eq!(row.status, Status::Warn);
            assert!(!row.detail.contains("person@example.com"), "{row:?}");
        }
        let up = EndpointHealth { reachable: true, ..down.clone() };
        assert_eq!(model_rows(&[up], None)[0].status, Status::Ok);
        let off = EndpointHealth { enabled: false, ..down };
        assert_eq!(model_rows(&[off], None)[0].detail, "No model is switched on, so Eva's own chat cannot answer.");
    }

    #[test]
    fn a_chat_model_does_not_read_addresses_or_the_google_project() {
        let cfg = crate::config::load_config_str(
            "[[lanes]]\nid = \"demo\"\nlabel = \"Demo model\"\nkind = \"openai\"\nbase_url = \"http://192.0.2.10:9/v1\"\n\
             [[lanes]]\nid = \"cloud\"\nlabel = \"Cloud (demo-project)\"\nkind = \"vertex\"\nproject_id = \"demo-project\"\n",
        )
        .unwrap();
        let names = model_names_for_chat(&cfg);
        let away = EndpointHealth {
            base_url: "http://192.0.2.10:9/v1".into(),
            next_step: "Check that 192.0.2.10 is switched on and its model server runs. Eva tries again by herself.".into(),
            ..health("not answering")
        };
        let cloud = EndpointHealth {
            tier: "cloud".into(),
            label: "Cloud (demo-project)".into(),
            base_url: "vertex://demo-project/global".into(),
            ..health("not answering")
        };
        // The owner's own page does name the computer.
        assert!(model_rows(&[away.clone()], None)[0].fix.contains("192.0.2.10"));
        let models: Vec<_> = [away, cloud].into_iter().map(|model| without_addresses(model, &names)).collect();
        let text = format!("{:?}", model_rows(&models, None));
        assert!(text.contains("the computer of this model is switched on"), "{text}");
        assert!(text.contains("Model: Demo model") && text.contains("Model: Cloud (Google project)"), "{text}");
        assert!(!text.contains("192.0.2.10") && !text.contains("demo-project"), "{text}");
        // It says where the person finds the address, and only for a server that has one.
        assert_eq!(text.matches("[Models](#/models)").count(), 1, "{text}");
    }

    #[test]
    fn a_repair_uses_the_daemons_own_reader_and_covers_only_what_was_shown() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(SETTINGS_FILE);
        std::fs::write(&file, "[chat]\napproval_wait_secs = \"soon\"\n").unwrap();
        std::fs::write(dir.path().join(LAST_GOOD_SETTINGS_FILE), "owner_name = \"Alex\"\n").unwrap();
        let row = check_row(dir.path(), "settings-file").unwrap();
        assert_eq!(row.status, Status::Fail, "{row:?}");
        assert!(!row.detail.contains("soon"), "{row:?}");

        let shown = repair_fingerprint(dir.path(), &row);
        assert_eq!(shown, repair_fingerprint(dir.path(), &row));
        std::fs::write(&file, "[chat]\napproval_wait_secs = \"later\"\n").unwrap();
        assert_ne!(shown, repair_fingerprint(dir.path(), &row));
        // A file that cannot be opened is neither an empty file nor no file.
        let mut seen = vec![shown];
        std::fs::write(&file, "").unwrap();
        seen.push(repair_fingerprint(dir.path(), &row));
        std::fs::remove_file(&file).unwrap();
        seen.push(repair_fingerprint(dir.path(), &row));
        std::fs::create_dir(&file).unwrap();
        seen.push(repair_fingerprint(dir.path(), &row));
        std::fs::remove_dir(&file).unwrap();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), 4, "{seen:?}");
        std::fs::write(&file, "[chat]\napproval_wait_secs = \"later\"\n").unwrap();

        let cfg = EvaConfig::default();
        let planned = repair(&cfg, dir.path(), "settings-file", None, true).unwrap();
        assert_eq!(planned.outcome, Outcome::Planned);
        let done = repair(&cfg, dir.path(), "settings-file", None, false).unwrap();
        assert_eq!(done.outcome, Outcome::Repaired, "{done:?}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "owner_name = \"Alex\"\n");
        assert!(repair(&cfg, dir.path(), "no-such-check", None, false).is_none());
    }
}

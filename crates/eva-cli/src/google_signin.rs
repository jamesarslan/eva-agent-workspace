//! Shared Google sign-in helpers for `eva`, `eva run`, and `eva doctor`.
//!
//! Uses `eva_turns::google_key` so terminal commands, Chat, Work, and `eva doctor` agree on
//! when an API-key lane or saved key model stands in for a dead `gcloud` sign-in.

use crate::settings_cmd::{EffectiveSettings, Provider, ValueSource};
use crate::ConfiguredLane;
use eva_doctor::{check_lane_key, HostEnv, LaneKeySource, Status};
use eva_router::{ApiKey, Lane, LaneKind, LaneLimits, ModelPurpose};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::time::Duration;

#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub(crate) struct DbModelChoices {
    order: Vec<String>,
    pub(crate) off: Vec<String>,
    takes_over: Option<bool>,
    #[serde(skip)]
    eva_preset: Option<String>,
    #[serde(skip)]
    api_default_pinned: bool,
}

fn read_db_choices(data_dir: &Path) -> DbModelChoices {
    let path = data_dir.join("eva.db");
    if !path.is_file() {
        return DbModelChoices::default();
    }
    let Ok(conn) = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return DbModelChoices::default();
    };
    let _ = conn.busy_timeout(Duration::from_millis(500));
    let setting = |key: &str| -> Option<String> {
        conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).ok()
    };
    let mut out: DbModelChoices = setting("models.order")
        .and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default();
    if let Some(raw) = setting("harness.defaults") {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
            let eva = &val["local"]["eva"];
            if eva["default_account_id"].as_str().is_some_and(|s| !s.is_empty()) {
                out.api_default_pinned = true;
            } else if eva["default_preset"] == "default" {
                return out;
            } else if let Some(preset) = eva["default_preset"].as_str().and_then(|s| s.strip_prefix("lane:")) {
                out.eva_preset = Some(preset.to_string());
            }
        }
    }
    if out.eva_preset.is_none()
        && !out.api_default_pinned
        && setting("model_router.default_provider").is_some_and(|s| !s.trim().is_empty())
    {
        out.api_default_pinned = true;
    }
    out
}

/// Folder chat can resolve an expired sign-in before it asks the connector.
pub(crate) fn key_retry_choices(data_dir: &Path) -> Option<DbModelChoices> {
    let choices = read_db_choices(data_dir);
    (choices.takes_over != Some(false)).then_some(choices)
}

fn to_router_lane(lane: &ConfiguredLane, has_key: bool) -> Option<Lane> {
    if lane.kind != "vertex" || !crate::harness_cmd::usable(lane) || crate::lane_credentials_file(lane).is_some()
        || lane.reach.policy.as_ref().is_some_and(|p| p.read_only)
    {
        return None;
    }
    Some(Lane {
        id: lane.id.clone(),
        label: lane.label.clone(),
        enabled: true,
        kind: LaneKind::Vertex {
            project_id: lane.reach.project_id.clone(),
            location: lane.reach.location.clone(),
            model: lane.reach.model.clone(),
            fast_model: String::new(),
            api_key: has_key.then(|| ApiKey::new("configured")),
            credentials_file: None,
        },
        purposes: Vec::new(),
        limits: LaneLimits {
            thinking_level: lane.reach.thinking_level.clone(),
            ..Default::default()
        },
        read_only: false,
    })
}

fn failed_adc_lane(id: Option<&str>, project: &str, model: &str, thinking: &str) -> Lane {
    Lane {
        id: id.unwrap_or("").to_string(),
        label: model.to_string(),
        enabled: true,
        kind: LaneKind::Vertex {
            project_id: project.trim().to_string(),
            location: "global".into(),
            model: model.to_string(),
            fast_model: String::new(),
            api_key: None,
            credentials_file: None,
        },
        purposes: Vec::new(),
        limits: LaneLimits {
            thinking_level: thinking.to_string(),
            ..Default::default()
        },
        read_only: false,
    }
}

/// Find an enabled, non-excluded API-key `ConfiguredLane` for the exact same Vertex model,
/// honoring `models.order` switches in `eva.db`. Never treats a service-account lane or JSON file
/// as an API key.
pub(crate) fn find_key_stand_in(
    data_dir: &Path,
    failed_lane_id: Option<&str>,
    failed_project: &str,
    model: &str,
    thinking: &str,
    lanes: &[ConfiguredLane],
) -> Option<ConfiguredLane> {
    find_key_stand_in_with_home(
        data_dir,
        failed_lane_id,
        failed_project,
        model,
        thinking,
        lanes,
        &crate::base::home_dir(),
    )
}

fn find_key_stand_in_with_home(
    data_dir: &Path,
    failed_lane_id: Option<&str>,
    failed_project: &str,
    model: &str,
    thinking: &str,
    lanes: &[ConfiguredLane],
    home: &Path,
) -> Option<ConfiguredLane> {
    let choices = key_retry_choices(data_dir)?;
    let excluded: Vec<&str> = choices.off.iter().map(String::as_str).collect();
    let failed = failed_adc_lane(failed_lane_id, failed_project, model, thinking);
    let router_lanes: Vec<Lane> = lanes
        .iter()
        .filter_map(|lane| {
            let keyed = if !lane.reach.inline_key.is_empty() {
                true
            } else if crate::lane_uses_api_key(lane) {
                match lane.key_spec.as_ref().map(|s| &s.source) {
                    Some(LaneKeySource::KeyFile(raw)) => {
                        eva_router::read_api_key_file(raw, Some(home)).is_ok()
                    }
                    Some(LaneKeySource::CredentialsFile(_)) => false,
                    _ => true,
                }
            } else {
                false
            };
            to_router_lane(lane, keyed)
        })
        .collect();
    let found = eva_turns::google_key::stand_in(
        &failed,
        ModelPurpose::Reasoning,
        &router_lanes,
        &excluded,
    )?;
    let mut matching = lanes.iter().filter(|lane| lane.id == found.id);
    let chosen = matching.next()?;
    matching.next().is_none().then(|| chosen.clone())
}

/// Whether the model asked first by Chat, Work, or `eva` needs Google sign-in and has no API key
/// standing in for that same model. Returns its readable name (e.g. `"Gemini 4 Neon"`).
pub(crate) fn first_model_needing_google_signin(
    data_dir: &Path,
    settings: Option<&EffectiveSettings>,
    configured_lanes: &[ConfiguredLane],
    env: &dyn HostEnv,
) -> Option<String> {
    let choices = read_db_choices(data_dir);
    let saved_google = crate::front::google::saved(data_dir);
    let excluded: Vec<&str> = choices.off.iter().map(String::as_str).collect();

    // Enabled API-key candidates whose keys are actually present on this computer.
    // Service-account lanes are distinct from API keys and never act as API-key stand-ins.
    let key_candidates: Vec<Lane> = configured_lanes
        .iter()
        .chain(saved_google.iter())
        .filter(|lane| choices.takes_over != Some(false) && lane.kind == "vertex" && !choices.off.contains(&lane.id))
        .filter(|lane| {
            if !lane.reach.inline_key.is_empty() {
                true
            } else if crate::lane_uses_api_key(lane) {
                lane.key_spec
                    .as_ref()
                    .is_some_and(|spec| check_lane_key(env, spec).status == Status::Ok)
            } else {
                false
            }
        })
        .filter_map(|lane| to_router_lane(lane, true))
        .collect();

    let needs_signin = |lane: &ConfiguredLane, allow_key: bool| -> Option<String> {
        if lane.kind != "vertex" || lane.key_spec.is_some() || !lane.reach.inline_key.is_empty() {
            return None;
        }
        let model = lane.reach.model.trim();
        let model = if model.is_empty() {
            settings
                .and_then(|s| s.vertex_model.value.as_deref())
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .unwrap_or("gemini-4-neon")
        } else {
            model
        };
        let failed = failed_adc_lane(
            Some(&lane.id),
            &lane.reach.project_id,
            model,
            &lane.reach.thinking_level,
        );
        if allow_key && eva_turns::google_key::has_stand_in(&failed, ModelPurpose::Reasoning, &key_candidates, &excluded) {
            return None;
        }
        Some(eva_turns::google_key::readable_model_name(model))
    };

    let preset = eva_helpers::presets::selected(data_dir, None).ok().flatten();
    let pinned = preset.as_ref().and_then(|p| configured_lanes.iter().find(|l| {
        l.id == p.primary && !choices.off.contains(&l.id) && crate::harness_cmd::usable(l)
    }));
    // 1. Chat & Work default (respecting `models.order` and `harness.defaults`).
    if !choices.api_default_pinned {
        let mut ordered: Vec<&ConfiguredLane> = Vec::with_capacity(configured_lanes.len());
        for id in &choices.order {
            if let Some(lane) = configured_lanes.iter().find(|l| &l.id == id && !choices.off.contains(&l.id)) {
                ordered.push(lane);
            }
        }
        for lane in configured_lanes {
            if !choices.off.contains(&lane.id) && !ordered.iter().any(|l| l.id == lane.id) {
                ordered.push(lane);
            }
        }
        let daemon_first = match choices.eva_preset.as_deref() {
            Some(id) => ordered
                .iter()
                .copied()
                .chain(saved_google.iter())
                .find(|l| l.id == id),
            None if preset.is_some() => pinned,
            None => ordered.iter().copied().find(|l| crate::harness_cmd::usable(l)),
        };
        if let Some(name) = daemon_first.and_then(|l| needs_signin(l, choices.eva_preset.is_some() || preset.is_none())) {
            return Some(name);
        }
    }

    // 2. `eva` / `eva run` default (`settings.toml`, or first usable lane in `eva.toml` / saved).
    if preset.is_some() {
        return pinned.and_then(|l| needs_signin(l, false));
    }
    if let Some(set) = settings {
        if set.provider.source != ValueSource::Default && set.provider.value == Provider::Vertex {
            let model = set
                .vertex_model
                .value
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .unwrap_or("gemini-4-neon");
            let project = set.vertex_project.value.as_deref().unwrap_or("");
            let failed = failed_adc_lane(None, project, model, "");
            if !eva_turns::google_key::has_stand_in(&failed, ModelPurpose::Reasoning, &key_candidates, &excluded) {
                return Some(eva_turns::google_key::readable_model_name(model));
            }
            return None;
        }
        if set.provider.source != ValueSource::Default {
            return None;
        }
    }
    let first_cli = configured_lanes
        .iter()
        .find(|l| crate::harness_cmd::usable(l))
        .or_else(|| saved_google.iter().find(|l| crate::harness_cmd::usable(l)));
    first_cli.and_then(|l| needs_signin(l, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LaneReach;
    use eva_doctor::LaneKeySpec;
    use std::fs;

    struct FakeEnv {
        home: PathBuf,
        data: PathBuf,
    }

    impl HostEnv for FakeEnv {
        fn os(&self) -> eva_doctor::Os { eva_doctor::Os::Linux }
        fn arch(&self) -> &str { "x86_64" }
        fn run(&self, _argv: &[&str], _timeout: Duration) -> (Option<i32>, String) { (Some(0), String::new()) }
        fn which(&self, name: &str) -> Option<String> { (name == "gcloud").then(|| "/usr/bin/gcloud".into()) }
        fn read_file(&self, path: &Path) -> Option<String> { fs::read_to_string(path).ok() }
        fn is_file(&self, path: &Path) -> bool { path.is_file() }
        fn listening(&self, _port: u16) -> bool { false }
        fn local_text(&self, _port: u16, _path: &str) -> String { String::new() }
        fn env_var(&self, _name: &str) -> Option<String> { None }
        fn home_dir(&self) -> Option<PathBuf> { Some(self.home.clone()) }
        fn data_dir(&self) -> PathBuf { self.data.clone() }
        fn ensure_writable(&self, _dir: &Path) -> bool { true }
        fn dir_mode(&self, _dir: &Path) -> Option<u32> { Some(0o700) }
        fn free_bytes(&self, _dir: &Path) -> Option<u64> { Some(10 * 1024 * 1024 * 1024) }
    }

    fn vertex_lane(id: &str, project_id: &str, model: &str, source: Option<LaneKeySource>) -> ConfiguredLane {
        ConfiguredLane {
            id: id.into(),
            label: id.into(),
            kind: "vertex".into(),
            key_spec: source.map(|source| LaneKeySpec {
                lane_id: id.into(),
                label: id.into(),
                source,
            }),
            reach: LaneReach {
                project_id: project_id.into(),
                location: "global".into(),
                model: model.into(),
                ..LaneReach::default()
            },
        }
    }

    #[test]
    fn a_key_cannot_bypass_the_owners_takeover_switch_or_worker_scope() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path();
        let db = Connection::open(data.join("eva.db")).unwrap();
        db.execute_batch("CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
            INSERT INTO settings VALUES ('model_router.default_provider', 'demo');
            INSERT INTO settings VALUES ('models.order', '{\"takes_over\":false}');").unwrap();
        assert!(read_db_choices(data).api_default_pinned);
        db.execute("INSERT INTO settings VALUES ('harness.defaults', ?1)", [r#"{"local":{"eva":{"default_preset":"default"}}}"#]).unwrap();
        assert!(!read_db_choices(data).api_default_pinned);
        let mut lane = vertex_lane("key", "", "gemini-4-carbon", Some(LaneKeySource::InlinePresent));
        lane.reach.inline_key = "made-up-key".into();
        let pick = |lane: &ConfiguredLane| find_key_stand_in_with_home(
            data, Some("adc"), "demo", "gemini-4-carbon", "high", std::slice::from_ref(lane), data,
        );
        assert!(pick(&lane).is_none());
        db.execute("UPDATE settings SET value='{}' WHERE key='models.order'", []).unwrap();
        assert_eq!(pick(&lane).unwrap().id, "key");
        lane.reach.policy = Some(crate::lanes_cmd::LanePolicy {
            purposes: vec![ModelPurpose::Compaction], ..Default::default()
        });
        assert!(pick(&lane).is_none());
    }

    #[test]
    fn stand_in_and_doctor_never_treat_service_account_json_as_api_key() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data = tmp.path().join("data");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&data).unwrap();

        let sa_path = home.join("demo-sa.json");
        fs::write(
            &sa_path,
            r#"{"type":"service_account","project_id":"demo-proj-a","private_key":"made-up-key"}"#,
        )
        .unwrap();
        let good_key = home.join("demo-key.txt");
        fs::write(&good_key, "made-up-vertex-key-file-123\n").unwrap();

        let adc = vertex_lane("v-adc", "demo-proj-a", "gemini-4-neon", None);
        let sa = vertex_lane(
            "v-sa",
            "demo-proj-a",
            "gemini-4-neon",
            Some(LaneKeySource::CredentialsFile("~/demo-sa.json".into())),
        );
        let json_as_key = vertex_lane(
            "v-json-key",
            "",
            "gemini-4-neon",
            Some(LaneKeySource::KeyFile("~/demo-sa.json".into())),
        );
        let other_proj_key = vertex_lane(
            "v-other-proj-key",
            "demo-proj-b",
            "gemini-4-neon",
            Some(LaneKeySource::KeyFile("~/demo-key.txt".into())),
        );
        let file_key = vertex_lane(
            "v-file-key",
            "",
            "gemini-4-neon",
            Some(LaneKeySource::KeyFile("~/demo-key.txt".into())),
        );

        // Service account lane, SA JSON placed in api_key_file, and another project's key lane
        // must never stand in for personal Google sign-in.
        let blocked = [adc.clone(), sa.clone(), json_as_key.clone(), other_proj_key.clone()];
        assert!(find_key_stand_in_with_home(&data, Some("v-adc"), "demo-proj-a", "gemini-4-neon", "", &blocked, &home).is_none());

        // Doctor also sees that v-adc has no API-key stand-in when only SA / JSON-as-key / wrong-project key exist.
        let env = FakeEnv { home: home.clone(), data: data.clone() };
        assert_eq!(
            first_model_needing_google_signin(&data, None, &blocked, &env).as_deref(),
            Some("Gemini 4 Neon")
        );

        // A valid same-model API key file stands in and suppresses doctor's first-model failure.
        let with_key = [adc, sa, json_as_key, other_proj_key, file_key];
        let picked = find_key_stand_in_with_home(&data, Some("v-adc"), "demo-proj-a", "gemini-4-neon", "", &with_key, &home)
            .expect("valid api_key_file lane should stand in");
        assert_eq!(picked.id, "v-file-key");
        assert_eq!(first_model_needing_google_signin(&data, None, &with_key, &env), None);
    }
}

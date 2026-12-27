//! A default for new terminal folders. Keep it separate from per-folder history
//! and from the daemon's order. No URL, model credential or command is saved.
use super::{last, models};
use crate::harness_cmd::HarnessCommonArgs;
use crate::lanes_cmd::{hold_settings, validate_lane_name, write_file_atomic};
use crate::{emit_error, out_line, print_json, ConfiguredLane};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn file(data: &Path) -> PathBuf {
    data.join("terminal").join("default-lane")
}

pub(super) fn read(data: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(file(data)) {
        Ok(value) => validate_lane_name(&value).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("Could not read the terminal default. Check eva lanes default.".into()),
    }
}

fn save(data: &Path, id: Option<&str>, lanes: &[ConfiguredLane]) -> Result<(), String> {
    let path = file(data);
    let _guard = hold_settings(&path).ok_or("Could not lock the terminal default. Try again.")?;
    if let Some(id) = id {
        let id = validate_lane_name(id)?;
        if lanes.iter().filter(|lane| lane.id == id).count() != 1 {
            return Err("Choose a single enabled lane ID from eva lanes list.".into());
        }
        write_file_atomic(&path, &id)
    } else {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("Could not clear the terminal default.".into()),
        }
    }
}

#[derive(Serialize)]
struct Selection {
    default_lane: Option<String>,
    current_lane: Option<String>,
    /// Configured and enabled. A live probe is separate.
    available: bool,
    /// The effective choice uses the same local preset, with no configured key.
    local_default: bool,
}

fn local(lane: &ConfiguredLane, chosen: &models::Chosen) -> bool {
    if lane.id != chosen.lane
        || lane.kind != "openai"
        || lane.key_spec.is_some()
        || !lane.reach.inline_key.is_empty()
        || !chosen.key_env.is_empty()
        || !chosen.account.is_empty()
        || (!chosen.model.is_empty() && chosen.model != lane.reach.model)
    {
        return false;
    }
    url::Url::parse(&lane.reach.base_url).is_ok_and(|url| loopback(&url))
}

fn loopback(url: &url::Url) -> bool {
    url.scheme() == "http"
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        }
}

/// Older endpoint tiers have no key field. If one names credentials (or any
/// unfamiliar setting), never turn it into an anonymous model or probe it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyEndpoint {
    enabled: bool,
    #[serde(default)]
    label: String,
    base_url: String,
    model: String,
    timeout_secs: Option<u64>,
}

pub(crate) fn legacy(data: &Path, models: crate::DaemonModelsSection) -> Vec<ConfiguredLane> {
    [
        ("tier2_windows_gpu", models.tier2_windows_gpu),
        ("tier4_fedora_local", models.tier4_fedora_local),
    ]
    .into_iter()
    .filter_map(|(id, entry)| {
        let endpoint: LegacyEndpoint = entry?.try_into().ok()?;
        let url = url::Url::parse(&endpoint.base_url).ok()?;
        if !endpoint.enabled
            || endpoint.model.trim().is_empty()
            || !loopback(&url)
            || !matches!(url.path(), "/" | "/v1" | "/v1/")
            || url.as_str().trim_end_matches('/') != endpoint.base_url.trim_end_matches('/')
        {
            return None;
        }
        #[cfg(feature = "full")]
        if crate::serve_cmd::managed_server_vault_account_for_url(data, &endpoint.base_url).is_some() {
            return None;
        }
        #[cfg(not(feature = "full"))]
        let _ = data;
        Some(ConfiguredLane {
            id: id.into(),
            label: if endpoint.label.trim().is_empty() { id.into() } else { endpoint.label },
            kind: "openai".into(),
            key_spec: None,
            reach: crate::LaneReach {
                legacy_local: true,
                base_url: endpoint.base_url,
                model: endpoint.model.trim().to_owned(),
                timeout_secs: endpoint.timeout_secs.filter(|&s| s > 0),
                ..Default::default()
            },
        })
    })
    .collect()
}

fn selection(data: &Path, folder: &Path, lanes: &[ConfiguredLane]) -> Result<Selection, String> {
    let default_lane = read(data)?;
    let configured = lanes
        .iter()
        .find(|lane| Some(&lane.id) == default_lane.as_ref());
    let last = last::Last::of(std::fs::read_to_string(last::file(data)).ok().as_deref());
    let chosen =
        models::at_start(data, folder, &last, &HarnessCommonArgs::default()).map(|(c, _)| c);
    let local_default = configured
        .zip(chosen.as_ref())
        .is_some_and(|(lane, c)| local(lane, c));
    let current_lane = chosen.map(|c| c.lane).filter(|id| !id.is_empty());
    Ok(Selection {
        default_lane,
        current_lane,
        available: configured.is_some(),
        local_default,
    })
}

pub(crate) fn run(data: &Path, id: Option<&str>, clear: bool, json: bool) -> io::Result<ExitCode> {
    let change = id.is_some() || clear;
    let result = (|| {
        let folder = super::folder_of(&HarnessCommonArgs::default())?;
        let lanes = models::lanes(data);
        if change {
            save(data, id, &lanes)?;
        }
        selection(data, &folder, &lanes)
    })();
    let result = match result {
        Ok(value) => value,
        Err(why) => return emit_error(&why, json, 1),
    };
    if json {
        return print_json(&result);
    }
    match &result.default_lane {
        Some(id) if result.available => out_line(&format!("New terminal folders use {id}."))?,
        Some(id) => out_line(&format!("The default lane {id} is unavailable. Use eva lanes default --clear or choose another ID."))?,
        None => out_line("New terminal folders use your usual model order.")?,
    }
    if let Some(id) = result.current_lane {
        out_line(&format!("This folder uses {id}."))?;
    } else {
        out_line("This folder has no selected lane. Use /model to see your choices.")?;
    }
    if !change {
        out_line("Use eva lanes default <ID> to set a default for new folders. Existing folder choices take priority.")?;
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use models::Chosen;
    const LANES: &str = r#"
[[lanes]]
id = "remote"
enabled = true
kind = "openai"
base_url = "https://models.example.com/v1"
model = "demo-large"
[[lanes]]
id = "desk"
enabled = true
kind = "openai"
base_url = "http://127.0.0.1:9/v1"
model = "demo-32b"
"#;

    #[test]
    fn a_legacy_local_tier_is_an_explicit_terminal_choice_only() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path();
        let here = data.join("one");
        let cfg = data.join("eva.toml");
        let local = r#"
[models.tier4_fedora_local]
enabled = true
label = "Desk"
base_url = "http://127.0.0.1:9/v1"
model = "demo-large"
timeout_secs = 60
"#;
        std::fs::write(&cfg, local).unwrap();
        assert!(crate::try_load_configured_lanes(data, false).unwrap().is_empty());
        let lanes = models::lanes(data);
        assert_eq!(lanes.len(), 1);
        let id = "tier4_fedora_local";
        assert_eq!(lanes[0].id, id);
        assert_eq!(lanes[0].reach.timeout_secs, Some(60));
        assert_eq!(selection(data, &here, &lanes).unwrap().current_lane, None);
        save(data, Some(id), &lanes).unwrap();
        let selected = selection(data, &here, &lanes).unwrap();
        assert!(selected.local_default && selected.available);
        assert_eq!(selected.current_lane.as_deref(), Some(id));
        models::keep(data, &here, &Chosen { lane: id.into(), ..Default::default() });
        save(data, None, &lanes).unwrap();
        let other = data.join("two");
        assert_eq!(selection(data, &here, &lanes).unwrap().current_lane.as_deref(), Some(id));
        assert_eq!(selection(data, &other, &lanes).unwrap().current_lane, None);
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), local);

        let vertex = "[models.tier1_vertex_adc]\nenabled = true\nproject_id = \"demo-project\"\n";
        std::fs::write(&cfg, format!("{vertex}{local}")).unwrap();
        let lanes = models::lanes(data);
        assert_eq!(selection(data, &other, &lanes).unwrap().current_lane.as_deref(), Some("tier1_vertex_adc"));
        save(data, Some(id), &lanes).unwrap();
        assert!(selection(data, &other, &lanes).unwrap().local_default);
        std::fs::write(&cfg, format!("{local}{LANES}")).unwrap();
        let stale = selection(data, &other, &models::lanes(data)).unwrap();
        assert!(!stale.available && !stale.local_default && stale.current_lane.is_none());
    }

    #[test]
    fn a_key_or_an_untrusted_address_never_becomes_an_anonymous_legacy_endpoint() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path();
        let config = data.join("eva.toml");
        let valid = "[models.tier2_windows_gpu]\nenabled = true\nmodel = \"demo\"\nbase_url = \"http://[::1]:9/v1\"\n";
        std::fs::write(&config, valid).unwrap();
        assert_eq!(models::lanes(data)[0].id, "tier2_windows_gpu");
        for bad in [
            valid.replace("true", "false"),
            valid.replace("enabled = true", ""),
            valid.replace("[::1]", "example.com"),
            valid.replace("[::1]", "user@[::1]"),
            valid.replace("/v1", "/v1?test"),
            valid.replace("/v1", "/proxy/v1"),
            valid.replace("demo", ""),
            format!("{valid}api_key_env = \"EXAMPLE_KEY\""),
            format!("{valid}api_key = \"env:EXAMPLE_KEY\""),
            format!("{valid}vault_key = \"demo\""),
            format!("{valid}api_key_file = \"demo\""),
            format!("{valid}credentials_file = \"demo\""),
        ] {
            std::fs::write(&config, bad).unwrap();
            assert!(crate::terminal_lanes(data).unwrap().is_empty());
        }
    }

    #[test]
    fn terminal_default_overrides_the_shared_provider_without_changing_it() {
        let scratch = tempfile::tempdir().unwrap();
        let data = scratch.path();
        let settings = data.join(crate::settings_cmd::SETTINGS_FILE_NAME);
        let cloud = "[model]\nprovider = \"vertex\"\n[vertex]\nproject = \"demo-project\"\nmodel = \"demo-cloud\"\n";
        std::fs::write(&settings, cloud).unwrap();
        let config = data.join("eva.toml");
        std::fs::write(&config, LANES).unwrap();
        let lanes = models::lanes(data);
        let here = data.join("new");
        let start = || {
            models::at_start(data, &here, &last::Last::default(), &HarnessCommonArgs::default())
                .map(|(chosen, _)| chosen)
        };
        assert_eq!(start().unwrap().provider, "vertex");
        save(data, Some("desk"), &lanes).unwrap();
        assert_eq!(start().unwrap().lane, "desk");
        assert!(selection(data, &here, &lanes).unwrap().local_default);
        std::fs::write(&config, LANES.replace("id = \"desk\"", "id = \"other\"")).unwrap();
        assert!(start().is_none(), "a missing pin must not fall through to the cloud");
        save(data, None, &lanes).unwrap();
        assert_eq!(start().unwrap().model, "demo-cloud");
        assert_eq!(std::fs::read_to_string(settings).unwrap(), cloud);
    }

    #[test]
    fn terminal_default_applies_only_after_explicit_and_saved_folder_choices() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path();
        let config = data.join("eva.toml");
        std::fs::write(&config, LANES).unwrap();
        let lanes = models::lanes(data);
        let here = data.join("current");
        let other = data.join("other");
        assert_eq!(
            selection(data, &here, &lanes)
                .unwrap()
                .current_lane
                .as_deref(),
            Some("remote")
        );
        save(data, Some("desk"), &lanes).unwrap();
        assert!(save(data, Some("missing"), &lanes).is_err());
        assert_eq!(read(data).unwrap().as_deref(), Some("desk"));
        assert!(selection(data, &here, &lanes).unwrap().local_default);
        let args = HarnessCommonArgs {
            lane: Some("remote".into()),
            ..Default::default()
        };
        assert_eq!(
            models::at_start(data, &here, &last::Last::default(), &args)
                .unwrap()
                .0
                .lane,
            "remote"
        );
        models::keep(
            data,
            &here,
            &Chosen {
                lane: "remote".into(),
                ..Default::default()
            },
        );
        let saved = selection(data, &here, &lanes).unwrap();
        assert_eq!(saved.current_lane.as_deref(), Some("remote"));
        assert!(!saved.local_default);
        assert!(selection(data, &other, &lanes).unwrap().local_default);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), LANES);
        std::fs::write(&config, LANES.replace("id = \"desk\"", "id = \"another\"")).unwrap();
        let stale = selection(data, &other, &models::lanes(data)).unwrap();
        assert!(!stale.available && !stale.local_default && stale.current_lane.is_none());
        save(data, None, &lanes).unwrap();
        assert_eq!(read(data).unwrap(), None);
        assert_eq!(
            selection(data, &other, &lanes)
                .unwrap()
                .current_lane
                .as_deref(),
            Some("remote")
        );
    }

    #[test]
    fn checking_the_local_default_does_not_expose_endpoints_or_accept_other_models() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path();
        std::fs::write(data.join("eva.toml"), LANES).unwrap();
        let lanes = models::lanes(data);
        let here = data.join("empty");
        save(data, Some("remote"), &lanes).unwrap();
        let remote = selection(data, &here, &lanes).unwrap();
        assert!(!remote.local_default);
        assert!(!serde_json::to_string(&remote)
            .unwrap()
            .contains("example.com"));
        save(data, Some("desk"), &lanes).unwrap();
        models::keep(
            data,
            &here,
            &Chosen {
                lane: "desk".into(),
                model: "another".into(),
                ..Default::default()
            },
        );
        assert!(!selection(data, &here, &lanes).unwrap().local_default);
    }
}

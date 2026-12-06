//! Built-in pack definitions embedded from JSON data files.

use crate::types::{Pack, PackError};

const PAID_CHAT_JSON: &str = include_str!("../packs/paid-chat.json");
const PRIVATE_CHAT_JSON: &str = include_str!("../packs/private-chat.json");
const CODING_HELPER_JSON: &str = include_str!("../packs/coding-helper.json");
const RESEARCH_READING_JSON: &str = include_str!("../packs/research-reading.json");
const RECORDING_NOTES_JSON: &str = include_str!("../packs/recording-notes.json");

const BUILTIN_PACK_JSONS: &[(&str, &str)] = &[
    ("paid-chat.json", PAID_CHAT_JSON),
    ("private-chat.json", PRIVATE_CHAT_JSON),
    ("coding-helper.json", CODING_HELPER_JSON),
    ("research-reading.json", RESEARCH_READING_JSON),
    ("recording-notes.json", RECORDING_NOTES_JSON),
];

/// Validate a pack definition against the shipped starter kits and plugin catalogue.
pub fn validate_pack(pack: &Pack) -> Result<(), PackError> {
    if pack.id.trim().is_empty() {
        return Err(PackError::DamagedRecord(
            "Pack definition is missing an identifier.".to_string(),
        ));
    }
    if pack.name.trim().is_empty() || pack.summary.trim().is_empty() {
        return Err(PackError::DamagedRecord(format!(
            "Pack '{}' is missing its name or summary.",
            pack.id
        )));
    }
    if pack.needs.iter().any(|item| item.trim().is_empty()) {
        return Err(PackError::DamagedRecord(format!(
            "Pack '{}' contains an empty item in its needs list.",
            pack.id
        )));
    }
    for kit_id in &pack.kits {
        eva_kits::load_kit(kit_id).map_err(|err| {
            PackError::Kit(format!(
                "Pack '{}' references unknown starter kit '{}': {}",
                pack.id, kit_id, err
            ))
        })?;
    }
    if !pack.suggested_plugins.is_empty() {
        let plugin_catalog = eva_plugins::Catalog::default_shipped()
            .map_err(|err| PackError::PluginCatalog(err.to_string()))?;
        for plugin_id in &pack.suggested_plugins {
            if plugin_catalog.get(plugin_id).is_none() {
                return Err(PackError::PluginCatalog(format!(
                    "Pack '{}' suggests unknown plugin '{}'.",
                    pack.id, plugin_id
                )));
            }
        }
    }
    Ok(())
}

/// Return all built-in packs in presentation order.
pub fn builtin_packs() -> Vec<Pack> {
    BUILTIN_PACK_JSONS
        .iter()
        .map(|(file, raw)| {
            let pack: Pack = serde_json::from_str(raw)
                .unwrap_or_else(|err| panic!("built-in pack {file} is invalid JSON: {err}"));
            validate_pack(&pack)
                .unwrap_or_else(|err| panic!("built-in pack {file} failed validation: {err}"));
            assert!(
                !pack.needs.is_empty(),
                "built-in pack {file} must list its needs in plain words"
            );
            pack
        })
        .collect()
}

/// Look up one built-in pack by identifier.
pub fn get_pack(id: &str) -> Option<Pack> {
    builtin_packs().into_iter().find(|p| p.id == id)
}

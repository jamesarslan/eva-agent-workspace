//! Persisted pack ownership record (`packs.json`), safe reference-counted removal,
//! and pack status listing.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use eva_hardware::HardwareInfo;

use crate::builtin::{builtin_packs, get_pack};
use crate::host::PackHost;
use crate::plan::plan_pack;
use crate::types::{
    KeptSharedFile, PackError, PackOptions, PackRef, PackState, PackStatus, PacksRegistry,
    RemoveReport, PACKS_RECORD_FILE, PACKS_SCHEMA_VERSION,
};

/// Path to `packs.json` inside `data_dir`.
pub fn registry_path(data_dir: &Path) -> PathBuf {
    data_dir.join(PACKS_RECORD_FILE)
}

/// Load `data_dir/packs.json`, returning an empty registry if the file does not exist yet.
pub fn load_registry(data_dir: &Path) -> Result<PacksRegistry, PackError> {
    let path = registry_path(data_dir);
    if !path.exists() {
        return Ok(PacksRegistry::default());
    }
    let raw = fs::read_to_string(&path).map_err(|err| {
        PackError::Io(format!(
            "Could not read pack record at {}: {err}",
            path.display()
        ))
    })?;
    let reg: PacksRegistry = serde_json::from_str(&raw).map_err(|err| {
        PackError::DamagedRecord(format!(
            "The pack record at {} cannot be read ({err}). Move it aside and set up your packs again.",
            path.display()
        ))
    })?;
    Ok(reg)
}

/// Atomically persist `reg` into `data_dir/packs.json`.
pub fn save_registry(data_dir: &Path, reg: &PacksRegistry) -> Result<(), PackError> {
    fs::create_dir_all(data_dir).map_err(|err| {
        PackError::Io(format!(
            "Could not create data folder {}: {err}",
            data_dir.display()
        ))
    })?;
    let mut to_write = reg.clone();
    to_write.schema = PACKS_SCHEMA_VERSION;
    let json = serde_json::to_string_pretty(&to_write)
        .map_err(|err| PackError::Io(format!("Could not serialize pack record: {err}")))?;

    let path = registry_path(data_dir);
    let tmp = data_dir.join(format!("{PACKS_RECORD_FILE}.tmp"));
    fs::write(&tmp, format!("{json}\n")).map_err(|err| {
        PackError::Io(format!(
            "Could not write pack record at {}: {err}",
            tmp.display()
        ))
    })?;
    fs::rename(&tmp, &path).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        PackError::Io(format!(
            "Could not save pack record at {}: {err}",
            path.display()
        ))
    })?;
    Ok(())
}

/// Normalize a path lexically (without requiring it to exist) for consistent set comparison.
pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Remove a pack from `data_dir/packs.json` and delete only the files it brought
/// that no other installed pack still needs.
///
/// Never touches user files, sessions, or `packs.json`.
pub fn remove_pack(data_dir: &Path, pack_id: &str) -> Result<RemoveReport, PackError> {
    let mut reg = load_registry(data_dir)?;
    let Some(removed_record) = reg.packs.remove(pack_id) else {
        return Ok(RemoveReport {
            pack_id: pack_id.to_string(),
            was_installed: false,
            removed_files: Vec::new(),
            kept_shared_files: Vec::new(),
            kept_shared: Vec::new(),
        });
    };

    // Collect every file still referenced by any remaining pack along with the packs using it.
    let mut still_needed: BTreeMap<PathBuf, Vec<PackRef>> = BTreeMap::new();
    for (other_id, rec) in &reg.packs {
        let other_name = get_pack(other_id)
            .map(|p| p.name)
            .unwrap_or_else(|| other_id.clone());
        let pack_ref = PackRef {
            id: other_id.clone(),
            name: other_name,
        };
        for p in &rec.files {
            let norm = normalize_path(p);
            let owners = still_needed.entry(norm).or_default();
            if !owners.iter().any(|existing| existing.id == pack_ref.id) {
                owners.push(pack_ref.clone());
            }
        }
    }

    let record_file = normalize_path(&registry_path(data_dir));
    let norm_data_dir = normalize_path(data_dir);
    let mut removed_files = Vec::new();
    let mut kept_shared_files = Vec::new();
    let mut kept_shared = Vec::new();
    let mut seen = BTreeSet::new();

    for file in &removed_record.files {
        let norm = normalize_path(file);
        if !seen.insert(norm.clone()) {
            continue;
        }
        // Never touch packs.json itself.
        if norm == record_file {
            continue;
        }
        if let Some(used_by) = still_needed.get(&norm) {
            kept_shared_files.push(file.clone());
            kept_shared.push(KeptSharedFile {
                file: file.clone(),
                used_by: used_by.clone(),
            });
            continue;
        }
        if file.is_file() {
            fs::remove_file(file).map_err(|err| {
                PackError::Io(format!(
                    "Could not remove file {} while removing pack '{pack_id}': {err}",
                    file.display()
                ))
            })?;
            removed_files.push(file.clone());
            prune_empty_parents(file, &norm_data_dir);
        }
    }

    save_registry(data_dir, &reg)?;

    Ok(RemoveReport {
        pack_id: pack_id.to_string(),
        was_installed: true,
        removed_files,
        kept_shared_files,
        kept_shared,
    })
}

/// Remove empty parent directories created for pack files, stopping at `stop_at` or
/// any top-level managed directory (`runtime`, `kits`, `models`) or non-empty folder.
fn prune_empty_parents(file: &Path, stop_at: &Path) {
    let mut cur = file.parent();
    while let Some(dir) = cur {
        let norm = normalize_path(dir);
        if norm == stop_at {
            break;
        }
        if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
            if matches!(name, "runtime" | "kits" | "models")
                && dir.parent().map(normalize_path).as_deref() == Some(stop_at)
            {
                let _ = fs::remove_dir(dir);
                break;
            }
        }
        if fs::remove_dir(dir).is_err() {
            break;
        }
        cur = dir.parent();
    }
}

/// List every built-in pack with its state on this computer (`NotSetUp`, `PartlySetUp`, or `Ready`)
/// and the download and disk space it needs before download.
pub fn list_packs(
    host: &dyn PackHost,
    hardware: &HardwareInfo,
    opts: &PackOptions,
) -> Result<Vec<PackState>, PackError> {
    let reg = load_registry(&opts.data_dir)?;
    let mut out = Vec::new();

    for pack in builtin_packs() {
        let record = reg.packs.get(&pack.id);
        let mut pack_opts = opts.clone();
        if let Some(rec) = record {
            if rec.without_local_model {
                pack_opts.without_local_model = true;
            }
            if let Some(ref existing) = rec.existing_local_model {
                if pack_opts.existing_local_model.is_none() && !pack_opts.force_own_model {
                    pack_opts.existing_local_model = Some(existing.clone());
                }
            }
        }

        let plan = plan_pack(host, &pack, hardware, &pack_opts)?;

        let status = match record {
            None => PackStatus::NotSetUp,
            Some(rec) => {
                let mut missing: Vec<String> = plan
                    .steps
                    .iter()
                    .filter(|s| !s.done)
                    .map(|s| s.description.clone())
                    .collect();
                if pack.model_kind.is_none() && opts.has_paid_lane == Some(false) {
                    missing.push("Add a paid model account in Settings".to_string());
                }
                if rec.complete && missing.is_empty() {
                    PackStatus::Ready
                } else {
                    let missing = if missing.is_empty() {
                        vec!["Finish pack setup.".to_string()]
                    } else {
                        missing
                    };
                    PackStatus::PartlySetUp { missing }
                }
            }
        };

        out.push(PackState {
            pack,
            status,
            download_bytes: plan.total_download_bytes,
            disk_bytes: plan.total_disk_bytes,
            local_model: plan.local_model,
            refusal: plan.refusal,
        });
    }

    Ok(out)
}

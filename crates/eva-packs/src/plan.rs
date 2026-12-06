//! Hardware-aware planning for packs: chooses a fitting local model via `eva-recommend`,
//! plans the local model server via `eva-engines`, inspects existing files via `eva-catalog`
//! and `eva-kits`, and checks disk space before anything is downloaded.

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use eva_catalog::{destination, Catalog, CatalogEntry, CatalogFs, ToolCalling, SPACE_HEADROOM_BYTES};
use eva_hardware::{Backend as HwBackend, GpuVendor, HardwareInfo};
use eva_recommend::{Backend as RecBackend, Fit, Hardware as RecHardware, Recommendation};
use ring::digest::{Context, SHA256};

use crate::builtin::validate_pack;
use crate::host::PackHost;
use crate::state::{load_registry, normalize_path};
use crate::types::{
    format_bytes, LocalModelOutcome, ModelKind, Pack, PackError, PackOptions, PackPlan, PackStep,
    StepKind,
};

/// Upper bound on resident weight bytes for `ModelKind::SmallAndQuick` candidates (~7 GiB).
const SMALL_AND_QUICK_MAX_RESIDENT_BYTES: u64 = 7 * 1024 * 1024 * 1024;

/// Minimum context length preferred for `ModelKind::LargeContext` candidates.
const LARGE_CONTEXT_MIN_TOKENS: u64 = 32_768;

/// Conservative unpacked disk multiplier for engine archives, matching `eva-engines::install`.
const ENGINE_UNPACK_DISK_MULTIPLIER: u64 = 3;

/// Convert an `eva-hardware` [`HardwareInfo`] report into an `eva-recommend` [`RecHardware`].
pub fn hardware_to_recommend(info: &HardwareInfo) -> RecHardware {
    let backend = match info.backend {
        HwBackend::Cuda => RecBackend::Cuda,
        HwBackend::Vulkan => RecBackend::Vulkan,
        HwBackend::Metal => RecBackend::Metal,
        HwBackend::Cpu => RecBackend::Cpu,
    };
    let gpu_vendor = match info.gpu_vendor {
        GpuVendor::None => None,
        other => Some(other.as_str().to_string()),
    };
    RecHardware {
        backend,
        ram_gib: info.ram_gib,
        memory_gib: info.memory_gib,
        free_gib: info.free_gib,
        working_set_gib: info.working_set_gib,
        gpu_vendor,
        unknown: info.unknown.clone(),
        notes: info.notes.clone(),
    }
}

/// Return the expected `(target_path, content)` list for a bundled starter kit inside `data_dir`.
pub(crate) fn kit_expected_files(
    data_dir: &Path,
    kit: &eva_kits::Kit,
) -> Result<Vec<(PathBuf, String)>, PackError> {
    let base = data_dir.join("kits").join(&kit.id);
    let mut out = Vec::new();
    if !kit.agents_md.is_empty() {
        out.push((base.join("AGENTS.md"), kit.agents_md.clone()));
    }
    for (skill_name, files) in &kit.skill_files {
        let skill_dir = safe_subpath(&base.join("skills"), skill_name)?;
        for (rel_path, content) in files {
            let target = safe_subpath(&skill_dir, rel_path)?;
            out.push((target, content.clone()));
        }
    }
    Ok(out)
}

fn safe_subpath(base: &Path, rel: &str) -> Result<PathBuf, PackError> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err(PackError::Kit(format!(
            "Refused unsafe kit path '{rel}'."
        )));
    }
    let mut joined = base.to_path_buf();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(part) => joined.push(part),
            _ => {
                return Err(PackError::Kit(format!(
                    "Refused unsafe kit path '{rel}'."
                )));
            }
        }
    }
    Ok(joined)
}

fn kit_missing_bytes(files: &[(PathBuf, String)], fs: &dyn CatalogFs) -> u64 {
    let mut missing = 0u64;
    for (path, content) in files {
        let expected_len = content.len() as u64;
        let present = fs.is_file(path).unwrap_or(false)
            && fs.file_size(path).ok() == Some(expected_len);
        if !present {
            missing = missing.saturating_add(expected_len);
        }
    }
    missing
}

/// Result of verifying every file of a catalog model entry against size and SHA-256 checksum.
#[derive(Debug, Clone)]
pub(crate) struct ModelVerification {
    pub installed: bool,
    pub remaining_bytes: u64,
    pub unknown_total: bool,
    pub missing_files: Vec<String>,
    pub damaged_files: Vec<(String, PathBuf)>,
    pub intact_count: usize,
}

fn file_sha256_hex(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut ctx = Context::new(&SHA256);
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    let digest = ctx.finish();
    let mut hex = String::with_capacity(digest.as_ref().len() * 2);
    for byte in digest.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Verify each file in `entry` for existence, expected byte size, and (when provided) SHA-256.
pub(crate) fn verify_model_files(
    entry: &CatalogEntry,
    models_dir: &Path,
    fs: &dyn CatalogFs,
) -> Result<ModelVerification, PackError> {
    let folder =
        destination(entry, models_dir).map_err(|err| PackError::Catalog(err.to_string()))?;
    let mut remaining_bytes = 0u64;
    let mut unknown_total = false;
    let mut missing_files = Vec::new();
    let mut damaged_files = Vec::new();
    let mut intact_count = 0usize;

    for file in &entry.files {
        let target = safe_subpath(&folder, &file.name)?;
        let exists = fs.is_file(&target).unwrap_or(false);
        if !exists {
            missing_files.push(file.name.clone());
            if file.bytes == 0 {
                unknown_total = true;
            } else {
                remaining_bytes = remaining_bytes.saturating_add(file.bytes);
            }
            continue;
        }

        let size_ok = if file.bytes > 0 {
            fs.file_size(&target).ok() == Some(file.bytes)
        } else {
            true
        };

        let sha_ok = match file.sha256.as_deref() {
            Some(expected) if size_ok => file_sha256_hex(&target)
                .map(|actual| actual.eq_ignore_ascii_case(expected))
                .unwrap_or(false),
            Some(_) => false,
            None => true,
        };

        if size_ok && sha_ok {
            intact_count += 1;
        } else {
            damaged_files.push((file.name.clone(), target));
            if file.bytes == 0 {
                unknown_total = true;
            } else {
                remaining_bytes = remaining_bytes.saturating_add(file.bytes);
            }
        }
    }

    let installed = missing_files.is_empty() && damaged_files.is_empty();
    Ok(ModelVerification {
        installed,
        remaining_bytes,
        unknown_total,
        missing_files,
        damaged_files,
        intact_count,
    })
}

/// Check whether any previously recorded engine runtime files for `pack_id` were removed by hand.
pub(crate) fn has_missing_recorded_runtime_files(
    data_dir: &Path,
    pack_id: &str,
    fs: &dyn CatalogFs,
) -> bool {
    let Ok(reg) = load_registry(data_dir) else {
        return false;
    };
    let Some(rec) = reg.packs.get(pack_id) else {
        return false;
    };
    if rec.engine_backend.is_none() {
        return false;
    }
    let runtime_root = normalize_path(&data_dir.join("runtime"));
    rec.files.iter().any(|path| {
        let norm = normalize_path(path);
        norm.starts_with(&runtime_root) && !fs.is_file(path).unwrap_or(false)
    })
}

/// Select the best catalog entry for `kind` on `hardware` using `eva_recommend::recommend`.
fn pick_model_for_kind(
    catalog: &Catalog,
    hardware: &RecHardware,
    kind: ModelKind,
) -> Option<(CatalogEntry, Recommendation)> {
    let filtered: Vec<&CatalogEntry> = match kind {
        ModelKind::SmallAndQuick => catalog
            .entries
            .iter()
            .filter(|e| e.resident_bytes <= SMALL_AND_QUICK_MAX_RESIDENT_BYTES)
            .collect(),
        ModelKind::GoodAtCode => catalog
            .entries
            .iter()
            .filter(|e| matches!(e.tool_calling, ToolCalling::Good | ToolCalling::Ok))
            .collect(),
        ModelKind::LargeContext => catalog
            .entries
            .iter()
            .filter(|e| e.settings.context >= LARGE_CONTEXT_MIN_TOKENS)
            .collect(),
    };

    if !filtered.is_empty() {
        let rec_entries: Vec<eva_recommend::CatalogEntry> =
            filtered.iter().map(|e| e.to_recommend_entry()).collect();
        let rec = eva_recommend::recommend(hardware, &rec_entries, None);
        if let Some(ref chosen) = rec.pick {
            let strong_fit = !matches!(chosen.sizing.fit, Fit::No | Fit::Try);
            if strong_fit || kind == ModelKind::SmallAndQuick {
                if let Some(entry) = catalog.entries.iter().find(|e| e.id == chosen.entry.id) {
                    return Some((entry.clone(), rec));
                }
            }
        }
    }

    // Fall back to the full catalog so smaller machines still get any model that fits.
    let all_rec: Vec<eva_recommend::CatalogEntry> = catalog
        .entries
        .iter()
        .map(CatalogEntry::to_recommend_entry)
        .collect();
    let rec = eva_recommend::recommend(hardware, &all_rec, None);
    let chosen = rec.pick.as_ref()?;
    let entry = catalog.entries.iter().find(|e| e.id == chosen.entry.id)?;
    Some((entry.clone(), rec))
}

fn plain_fit_note(fit: Fit) -> String {
    match fit {
        Fit::Comfortable => "Fits comfortably in this computer's memory.".to_string(),
        Fit::Tight => "A tight fit in this computer's memory; close large apps when running it.".to_string(),
        Fit::Listed => "Listed for this computer's memory size.".to_string(),
        Fit::Try => "Close other apps before starting it; this is the smallest model available.".to_string(),
        Fit::Unknown => "Sized using system memory because graphics memory could not be read.".to_string(),
        Fit::No => "Too large for this computer's memory.".to_string(),
    }
}

/// Produce a plan for setting up `pack` on this computer without downloading or writing anything.
pub fn plan_pack(
    host: &dyn PackHost,
    pack: &Pack,
    hardware: &HardwareInfo,
    opts: &PackOptions,
) -> Result<PackPlan, PackError> {
    validate_pack(pack)?;

    let mut steps = Vec::new();
    let mut refusal: Option<String> = None;

    let existing_record = load_registry(&opts.data_dir)
        .ok()
        .and_then(|reg| reg.packs.get(&pack.id).cloned());

    // 1. Local model + local model server steps (if the pack asks for a local model).
    let local_model = match pack.model_kind {
        None => LocalModelOutcome::NotNeeded,
        Some(_) if opts.without_local_model => {
            if !pack.allows_without_local_model() {
                refusal = Some(format!(
                    "\"{}\" needs a local model on this computer and cannot be set up without one.",
                    pack.name
                ));
            }
            LocalModelOutcome::SkippedByChoice
        }
        Some(_) if !opts.force_own_model && opts.existing_local_model.is_some() => {
            let existing = opts
                .existing_local_model
                .as_ref()
                .expect("checked is_some above");
            let note = format!(
                "Uses the model already answering on this computer: {}",
                existing.label
            );
            let done = existing_record
                .as_ref()
                .and_then(|r| r.existing_local_model.as_ref())
                == Some(existing);
            steps.push(PackStep {
                id: "existing-model".to_string(),
                description: note.clone(),
                download_bytes: 0,
                download_total_unknown: false,
                disk_bytes: 0,
                done,
                kind: StepKind::UseExistingModel {
                    label: existing.label.clone(),
                    address: existing.address.clone(),
                    model: existing.model.clone(),
                },
            });
            LocalModelOutcome::ExistingServer {
                label: existing.label.clone(),
                address: existing.address.clone(),
                model: existing.model.clone(),
                note,
            }
        }
        Some(kind) => {
            let catalog = host.model_catalog()?;
            let rec_hw = hardware_to_recommend(hardware);
            match pick_model_for_kind(&catalog, &rec_hw, kind) {
                Some((entry, rec)) => {
                    // Plan the local model server build via eva-engines.
                    let engine_catalog = host.engine_catalog();
                    let engine_plan = eva_engines::plan(
                        host.engine_host(),
                        &engine_catalog,
                        &opts.data_dir,
                        None,
                    )
                    .map_err(|err| PackError::Engine(err.to_string()))?;

                    if !engine_plan.supported {
                        refusal = Some(engine_plan.reason.clone());
                    }

                    let missing_runtime = has_missing_recorded_runtime_files(
                        &opts.data_dir,
                        &pack.id,
                        host.catalog_fs(),
                    );
                    let engine_done =
                        engine_plan.engine_ready && engine_plan.download_bytes == 0 && !missing_runtime;
                    let engine_download = if engine_done {
                        0
                    } else if engine_plan.download_bytes > 0 {
                        engine_plan.download_bytes
                    } else {
                        engine_plan.assets.iter().map(|a| a.size).sum()
                    };
                    let engine_download_unknown = !engine_done
                        && engine_plan
                            .assets
                            .iter()
                            .any(|a| (!a.installed || missing_runtime) && a.size == 0);
                    let engine_disk = engine_download.saturating_mul(ENGINE_UNPACK_DISK_MULTIPLIER);
                    let engine_desc = if engine_done {
                        "Local model runner is already installed.".to_string()
                    } else if missing_runtime {
                        "Repair the local model runner (missing files).".to_string()
                    } else {
                        "Download and install the local model runner for this computer.".to_string()
                    };

                    steps.push(PackStep {
                        id: "engine".to_string(),
                        description: engine_desc,
                        download_bytes: engine_download,
                        download_total_unknown: engine_download_unknown,
                        disk_bytes: engine_disk,
                        done: engine_done,
                        kind: StepKind::Engine {
                            backend: engine_plan.backend.clone(),
                            assets: engine_plan
                                .assets
                                .iter()
                                .map(|a| a.name.clone())
                                .collect(),
                        },
                    });

                    // Plan the model download, verifying file sizes and SHA-256 checksums.
                    let verification =
                        verify_model_files(&entry, &opts.models_dir, host.catalog_fs())?;
                    let remaining = if verification.installed {
                        0
                    } else {
                        verification.remaining_bytes
                    };
                    let model_desc = if verification.installed {
                        format!("Local model {} is already downloaded.", entry.label)
                    } else if !verification.damaged_files.is_empty()
                        || (verification.intact_count > 0 && !verification.missing_files.is_empty())
                    {
                        format!(
                            "Repair local model {} (re-download missing or damaged files).",
                            entry.label
                        )
                    } else {
                        format!(
                            "Download local model {} and verify its files.",
                            entry.label
                        )
                    };

                    steps.push(PackStep {
                        id: format!("model:{}", entry.id),
                        description: model_desc,
                        download_bytes: remaining,
                        download_total_unknown: !verification.installed
                            && verification.unknown_total,
                        disk_bytes: remaining,
                        done: verification.installed,
                        kind: StepKind::Model {
                            pick_id: entry.id.clone(),
                            model: entry.model.clone(),
                            label: entry.label.clone(),
                            repo: entry.repo.clone(),
                            files: entry.files.iter().map(|f| f.name.clone()).collect(),
                        },
                    });

                    let fit = rec
                        .pick
                        .as_ref()
                        .map(|p| p.sizing.fit)
                        .unwrap_or(Fit::Listed);
                    LocalModelOutcome::Selected {
                        pick_id: entry.id,
                        label: entry.label,
                        fit_note: plain_fit_note(fit),
                    }
                }
                None => {
                    let can_without = pack.allows_without_local_model();
                    let reason = format!(
                        "No {} local model in the catalog fits in this computer's memory.",
                        kind.label()
                    );
                    let offer = if can_without {
                        Some(format!(
                            "You can still set up \"{}\" without a local model and use a cloud model instead.",
                            pack.name
                        ))
                    } else {
                        None
                    };
                    refusal = Some(match &offer {
                        Some(msg) => format!("{reason} {msg}"),
                        None => format!(
                            "{reason} \"{}\" needs a local model to work.",
                            pack.name
                        ),
                    });
                    LocalModelOutcome::NoFit {
                        reason,
                        can_run_without_local_model: can_without,
                        offer,
                    }
                }
            }
        }
    };

    // 2. Starter kit steps (from eva-kits).
    for kit_id in &pack.kits {
        let kit = eva_kits::load_kit(kit_id).map_err(|err| PackError::Kit(err.to_string()))?;
        let files = kit_expected_files(&opts.data_dir, &kit)?;
        let missing_bytes = kit_missing_bytes(&files, host.catalog_fs());
        let done = missing_bytes == 0;
        let description = if done {
            format!("Starter kit {} is already set up.", kit.label)
        } else {
            format!(
                "Copy starter kit {} helper files into your Eva folder.",
                kit.label
            )
        };
        steps.push(PackStep {
            id: format!("kit:{}", kit.id),
            description,
            download_bytes: 0,
            download_total_unknown: false,
            disk_bytes: missing_bytes,
            done,
            kind: StepKind::Kit {
                kit_id: kit.id,
                label: kit.label,
            },
        });
    }

    // 3. Zero-download pack (no local model and no kits, e.g. "paid-chat").
    if steps.is_empty() && refusal.is_none() {
        let already_recorded = existing_record
            .as_ref()
            .map(|r| r.complete)
            .unwrap_or(false);
        let description = if already_recorded {
            "This pack is already marked ready with nothing to download.".to_string()
        } else {
            "Mark this pack as ready with nothing to download.".to_string()
        };
        steps.push(PackStep {
            id: "record".to_string(),
            description,
            download_bytes: 0,
            download_total_unknown: false,
            disk_bytes: 0,
            done: already_recorded,
            kind: StepKind::RecordOnly,
        });
    }

    let total_download_bytes: u64 = steps
        .iter()
        .filter(|s| !s.done)
        .map(|s| s.download_bytes)
        .sum();
    let total_download_unknown = steps.iter().any(|s| !s.done && s.download_total_unknown);
    let total_disk_bytes: u64 = steps
        .iter()
        .filter(|s| !s.done)
        .map(|s| s.disk_bytes)
        .sum();

    let free_disk_bytes = host.disk_space().free_bytes(&opts.data_dir).ok();
    if refusal.is_none() && total_disk_bytes > 0 {
        if let Some(free) = free_disk_bytes {
            let required = total_disk_bytes.saturating_add(SPACE_HEADROOM_BYTES);
            if free < required {
                let short = required - free;
                refusal = Some(format!(
                    "Not enough free disk space in {}. This pack needs {} plus a small safety margin, so free at least {} and try again.",
                    opts.data_dir.display(),
                    format_bytes(total_disk_bytes),
                    format_bytes(short),
                ));
            }
        }
    }

    Ok(PackPlan {
        pack_id: pack.id.clone(),
        pack_name: pack.name.clone(),
        data_dir: opts.data_dir.clone(),
        models_dir: opts.models_dir.clone(),
        local_model,
        steps,
        total_download_bytes,
        total_download_unknown,
        total_disk_bytes,
        free_disk_bytes,
        refusal,
        suggested_plugins: pack.suggested_plugins.clone(),
        optional_services: pack.optional_services.clone(),
    })
}

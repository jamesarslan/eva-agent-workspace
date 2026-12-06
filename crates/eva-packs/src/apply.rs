//! Applying a [`PackPlan`] with progress events, cooperative cancellation, resume support,
//! and incremental updates to `data_dir/packs.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eva_catalog::{
    destination, download_entry_with, CancelToken, CatalogEntry, DownloadError, DownloadOptions,
};
use eva_engines::{EngineError, InstallOptions};

use crate::host::PackHost;
use crate::plan::{
    has_missing_recorded_runtime_files, kit_expected_files, verify_model_files,
};
use crate::state::{load_registry, normalize_path, save_registry};
use crate::types::{
    ApplyReport, ExistingLocalModel, InstalledPackRecord, LocalModelOutcome, PackError, PackPlan,
    PackProgress, PackStep, StepKind, StepOutcome, StepReport, TotalBytes,
};

/// Minimum download duration before an estimated time left (`seconds_left`) is reported.
const ETA_MIN_ELAPSED: Duration = Duration::from_secs(5);

struct ProgressTracker {
    overall_total: TotalBytes,
    completed_download_bytes: u64,
    overall_done_bytes: u64,
    current_engine_assets: BTreeMap<String, u64>,
    download_started_at: Option<Instant>,
    download_start_bytes: u64,
}

impl ProgressTracker {
    fn from_plan(plan: &PackPlan) -> Self {
        let overall_total = if plan.total_download_unknown {
            TotalBytes::Unknown
        } else {
            TotalBytes::Known(plan.total_download_bytes)
        };
        Self {
            overall_total,
            completed_download_bytes: 0,
            overall_done_bytes: 0,
            current_engine_assets: BTreeMap::new(),
            download_started_at: None,
            download_start_bytes: 0,
        }
    }

    fn begin_step(&mut self) {
        self.current_engine_assets.clear();
    }

    fn finish_download_step(&mut self, planned_bytes: u64) {
        let target = self.completed_download_bytes.saturating_add(planned_bytes);
        self.completed_download_bytes = self.overall_done_bytes.max(target);
        self.overall_done_bytes = self.overall_done_bytes.max(self.completed_download_bytes);
        if let TotalBytes::Known(total) = self.overall_total {
            if self.overall_done_bytes > total {
                self.overall_total = TotalBytes::Known(self.overall_done_bytes);
            }
        }
        self.current_engine_assets.clear();
    }

    fn non_download_snapshot(&self) -> (u64, TotalBytes, Option<u64>) {
        (self.overall_done_bytes, self.overall_total, None)
    }

    fn compute_eta(&self, now: Instant) -> Option<u64> {
        let started_at = self.download_started_at?;
        let elapsed = now.saturating_duration_since(started_at);
        if elapsed < ETA_MIN_ELAPSED {
            return None;
        }
        let TotalBytes::Known(total) = self.overall_total else {
            return None;
        };
        let measured_bytes = self
            .overall_done_bytes
            .saturating_sub(self.download_start_bytes);
        if measured_bytes == 0 {
            return None;
        }
        let remaining = total.saturating_sub(self.overall_done_bytes);
        if remaining == 0 {
            return Some(0);
        }
        let rate = measured_bytes as f64 / elapsed.as_secs_f64();
        if rate <= 0.0 || !rate.is_finite() {
            return None;
        }
        Some((remaining as f64 / rate).ceil() as u64)
    }

    fn on_engine_event(
        &mut self,
        host: &dyn PackHost,
        ev: &eva_engines::ProgressEvent,
    ) -> (u64, TotalBytes, Option<u64>) {
        if ev.phase != "download" {
            return self.non_download_snapshot();
        }
        if ev.total.is_none() || ev.total == Some(0) {
            self.overall_total = TotalBytes::Unknown;
        }
        let now = host.now();
        if self.download_started_at.is_none() {
            self.download_started_at = Some(now);
            self.download_start_bytes = self.overall_done_bytes;
        }
        let key = ev.asset.clone().unwrap_or_else(|| {
            ev.index
                .map(|i| format!("asset-{i}"))
                .unwrap_or_else(|| "asset".to_string())
        });
        let asset_done = ev.done.unwrap_or(0);
        let entry = self.current_engine_assets.entry(key).or_insert(0);
        *entry = (*entry).max(asset_done);
        let step_done: u64 = self.current_engine_assets.values().copied().sum();
        let candidate = self.completed_download_bytes.saturating_add(step_done);
        self.overall_done_bytes = self.overall_done_bytes.max(candidate);
        if let TotalBytes::Known(total) = self.overall_total {
            if self.overall_done_bytes > total {
                self.overall_total = TotalBytes::Known(self.overall_done_bytes);
            }
        }
        let eta = self.compute_eta(now);
        (self.overall_done_bytes, self.overall_total, eta)
    }

    fn on_model_event(
        &mut self,
        host: &dyn PackHost,
        phase: &str,
        done: u64,
        total: u64,
        already_on_disk_bytes: u64,
    ) -> (u64, TotalBytes, Option<u64>) {
        if phase != "downloading" {
            return self.non_download_snapshot();
        }
        if total == 0 {
            self.overall_total = TotalBytes::Unknown;
        }
        let now = host.now();
        if self.download_started_at.is_none() {
            self.download_started_at = Some(now);
            self.download_start_bytes = self.overall_done_bytes;
        }
        let step_done = done.saturating_sub(already_on_disk_bytes);
        let candidate = self.completed_download_bytes.saturating_add(step_done);
        self.overall_done_bytes = self.overall_done_bytes.max(candidate);
        if let TotalBytes::Known(known_total) = self.overall_total {
            if self.overall_done_bytes > known_total {
                self.overall_total = TotalBytes::Known(self.overall_done_bytes);
            }
        }
        let eta = self.compute_eta(now);
        (self.overall_done_bytes, self.overall_total, eta)
    }
}

/// Apply a [`PackPlan`] step by step, emitting progress events and respecting `cancel`.
///
/// Finished steps (`step.done == true`) are not repeated. Stopping halfway records what was
/// completed so calling `plan_pack` and `apply_pack` again continues from where it left off.
pub fn apply_pack<F>(
    host: &dyn PackHost,
    plan: &PackPlan,
    cancel: Option<CancelToken>,
    mut progress: F,
) -> Result<ApplyReport, PackError>
where
    F: FnMut(PackProgress),
{
    if let Some(ref reason) = plan.refusal {
        return Err(PackError::Refused(reason.clone()));
    }

    fs::create_dir_all(&plan.data_dir).map_err(|err| {
        PackError::Io(format!(
            "Could not create data folder {}: {err}",
            plan.data_dir.display()
        ))
    })?;

    let mut reg = load_registry(&plan.data_dir)?;
    let mut record = reg
        .packs
        .get(&plan.pack_id)
        .cloned()
        .unwrap_or_else(|| InstalledPackRecord {
            pack_id: plan.pack_id.clone(),
            complete: false,
            without_local_model: matches!(plan.local_model, LocalModelOutcome::SkippedByChoice),
            existing_local_model: None,
            engine_backend: None,
            model_id: None,
            kits: Vec::new(),
            files: Vec::new(),
        });
    record.without_local_model = matches!(plan.local_model, LocalModelOutcome::SkippedByChoice);
    if !matches!(plan.local_model, LocalModelOutcome::ExistingServer { .. }) {
        record.existing_local_model = None;
    }

    let step_count = plan.steps.len();
    let mut reports = Vec::with_capacity(step_count);
    let mut tracker = ProgressTracker::from_plan(plan);

    for (idx, step) in plan.steps.iter().enumerate() {
        if is_cancelled(&cancel) {
            record.complete = false;
            reg.packs.insert(plan.pack_id.clone(), record);
            save_registry(&plan.data_dir, &reg)?;
            reports.push(StepReport {
                step_id: step.id.clone(),
                description: step.description.clone(),
                outcome: StepOutcome::Cancelled,
                detail: "Stopped before starting this step.".to_string(),
            });
            return Ok(ApplyReport {
                pack_id: plan.pack_id.clone(),
                completed: false,
                cancelled: true,
                steps: reports,
            });
        }

        if step.done {
            // Even when a step was already done (for example, a shared model installed by
            // another pack), record its files on this pack so removal keeps shared files.
            record_existing_step_ownership(host, plan, step, &mut record)?;
            reg.packs.insert(plan.pack_id.clone(), record.clone());
            save_registry(&plan.data_dir, &reg)?;

            let (overall_done_bytes, overall_total, seconds_left) = tracker.non_download_snapshot();
            progress(PackProgress {
                pack_id: plan.pack_id.clone(),
                step_id: step.id.clone(),
                step_index: idx + 1,
                step_count,
                phase: "already_done".to_string(),
                message: step.description.clone(),
                done_bytes: Some(0),
                total_bytes: Some(0),
                overall_done_bytes,
                overall_total,
                seconds_left,
            });

            reports.push(StepReport {
                step_id: step.id.clone(),
                description: step.description.clone(),
                outcome: StepOutcome::AlreadyDone,
                detail: step.description.clone(),
            });
            continue;
        }

        tracker.begin_step();

        match &step.kind {
            StepKind::Engine { backend, .. } => {
                if has_missing_recorded_runtime_files(
                    &plan.data_dir,
                    &plan.pack_id,
                    host.catalog_fs(),
                ) {
                    clear_runtime_installed_markers(&plan.data_dir);
                }
                let engine_catalog = host.engine_catalog();
                let install_opts = InstallOptions {
                    backend: Some(backend.clone()),
                    cancel: cancel.clone(),
                    ..InstallOptions::default()
                };
                let pack_id = plan.pack_id.clone();
                let step_id = step.id.clone();
                match eva_engines::install(
                    host.engine_host(),
                    &engine_catalog,
                    &plan.data_dir,
                    &install_opts,
                    |ev| {
                        let (overall_done_bytes, overall_total, seconds_left) =
                            tracker.on_engine_event(host, &ev);
                        progress(PackProgress {
                            pack_id: pack_id.clone(),
                            step_id: step_id.clone(),
                            step_index: idx + 1,
                            step_count,
                            phase: ev.phase,
                            message: ev.message,
                            done_bytes: ev.done,
                            total_bytes: ev.total,
                            overall_done_bytes,
                            overall_total,
                            seconds_left,
                        });
                    },
                ) {
                    Ok(res) => {
                        tracker.finish_download_step(step.download_bytes);
                        let engine_files = collect_runtime_files(&plan.data_dir);
                        merge_files(&mut record.files, engine_files);
                        record.engine_backend = Some(res.backend.clone());
                        record.complete = false;
                        reg.packs.insert(plan.pack_id.clone(), record.clone());
                        save_registry(&plan.data_dir, &reg)?;

                        reports.push(StepReport {
                            step_id: step.id.clone(),
                            description: step.description.clone(),
                            outcome: StepOutcome::Applied,
                            detail: format!("Installed local model runner ({}).", res.backend),
                        });
                    }
                    Err(EngineError::Cancelled) => {
                        record.complete = false;
                        reg.packs.insert(plan.pack_id.clone(), record);
                        save_registry(&plan.data_dir, &reg)?;
                        reports.push(StepReport {
                            step_id: step.id.clone(),
                            description: step.description.clone(),
                            outcome: StepOutcome::Cancelled,
                            detail: "Stopped while installing the local model runner.".to_string(),
                        });
                        return Ok(ApplyReport {
                            pack_id: plan.pack_id.clone(),
                            completed: false,
                            cancelled: true,
                            steps: reports,
                        });
                    }
                    Err(err) => {
                        record.complete = false;
                        reg.packs.insert(plan.pack_id.clone(), record);
                        save_registry(&plan.data_dir, &reg)?;
                        return Err(PackError::Engine(err.to_string()));
                    }
                }
            }

            StepKind::Model { pick_id, .. } => {
                let catalog = host.model_catalog()?;
                let entry = eva_catalog::entry(&catalog, pick_id)
                    .map_err(|err| PackError::Catalog(err.to_string()))?;

                // Remove any damaged files (wrong size or SHA-256) so download_entry_with
                // repairs only missing/damaged files and leaves intact files untouched.
                let verification =
                    verify_model_files(&entry, &plan.models_dir, host.catalog_fs())?;
                for (_, damaged_path) in &verification.damaged_files {
                    let _ = fs::remove_file(damaged_path);
                }
                let entry_total: u64 = entry.files.iter().map(|f| f.bytes).sum();
                let already_on_disk_bytes =
                    entry_total.saturating_sub(verification.remaining_bytes);

                let dl_opts = DownloadOptions {
                    cancel: cancel.clone(),
                    hub_base: host.download_hub_base(),
                    registry: host.download_registry(),
                    ..DownloadOptions::default()
                };
                let pack_id = plan.pack_id.clone();
                let step_id = step.id.clone();
                match download_entry_with(
                    &entry,
                    &plan.models_dir,
                    &dl_opts,
                    host.http_client(),
                    host.disk_space(),
                    |state| {
                        let phase = format!("{:?}", state.phase).to_lowercase();
                        let (overall_done_bytes, overall_total, seconds_left) = tracker
                            .on_model_event(
                                host,
                                &phase,
                                state.done,
                                state.total,
                                already_on_disk_bytes,
                            );
                        progress(PackProgress {
                            pack_id: pack_id.clone(),
                            step_id: step_id.clone(),
                            step_index: idx + 1,
                            step_count,
                            phase,
                            message: state.message,
                            done_bytes: Some(state.done),
                            total_bytes: Some(state.total),
                            overall_done_bytes,
                            overall_total,
                            seconds_left,
                        });
                    },
                ) {
                    Ok(_) => {
                        tracker.finish_download_step(step.download_bytes);
                        let model_files = expected_model_files(&entry, &plan.models_dir)?;
                        merge_files(&mut record.files, model_files);
                        record.model_id = Some(entry.id.clone());
                        record.complete = false;
                        reg.packs.insert(plan.pack_id.clone(), record.clone());
                        save_registry(&plan.data_dir, &reg)?;

                        reports.push(StepReport {
                            step_id: step.id.clone(),
                            description: step.description.clone(),
                            outcome: StepOutcome::Applied,
                            detail: format!("Downloaded and verified {}.", entry.label),
                        });
                    }
                    Err(DownloadError::Cancelled) => {
                        record.complete = false;
                        reg.packs.insert(plan.pack_id.clone(), record);
                        save_registry(&plan.data_dir, &reg)?;
                        reports.push(StepReport {
                            step_id: step.id.clone(),
                            description: step.description.clone(),
                            outcome: StepOutcome::Cancelled,
                            detail: format!(
                                "Stopped while downloading {}. Run setup again to resume.",
                                entry.label
                            ),
                        });
                        return Ok(ApplyReport {
                            pack_id: plan.pack_id.clone(),
                            completed: false,
                            cancelled: true,
                            steps: reports,
                        });
                    }
                    Err(err) => {
                        record.complete = false;
                        reg.packs.insert(plan.pack_id.clone(), record);
                        save_registry(&plan.data_dir, &reg)?;
                        return Err(PackError::Download(err.to_string()));
                    }
                }
            }

            StepKind::Kit { kit_id, label } => {
                let kit = eva_kits::load_kit(kit_id)
                    .map_err(|err| PackError::Kit(err.to_string()))?;
                let files = kit_expected_files(&plan.data_dir, &kit)?;
                let total_bytes: u64 = files.iter().map(|(_, c)| c.len() as u64).sum();
                let mut written_bytes: u64 = 0;
                let mut written_paths = Vec::with_capacity(files.len());

                for (path, content) in &files {
                    if is_cancelled(&cancel) {
                        merge_files(&mut record.files, written_paths);
                        record.complete = false;
                        reg.packs.insert(plan.pack_id.clone(), record);
                        save_registry(&plan.data_dir, &reg)?;
                        reports.push(StepReport {
                            step_id: step.id.clone(),
                            description: step.description.clone(),
                            outcome: StepOutcome::Cancelled,
                            detail: format!("Stopped while setting up starter kit {label}."),
                        });
                        return Ok(ApplyReport {
                            pack_id: plan.pack_id.clone(),
                            completed: false,
                            cancelled: true,
                            steps: reports,
                        });
                    }
                    if let Some(parent) = path.parent() {
                        fs::create_dir_all(parent).map_err(|err| {
                            PackError::Io(format!(
                                "Could not create folder {}: {err}",
                                parent.display()
                            ))
                        })?;
                    }
                    fs::write(path, content.as_bytes()).map_err(|err| {
                        PackError::Io(format!(
                            "Could not write starter kit file {}: {err}",
                            path.display()
                        ))
                    })?;
                    written_bytes = written_bytes.saturating_add(content.len() as u64);
                    written_paths.push(path.clone());
                    let (overall_done_bytes, overall_total, seconds_left) =
                        tracker.non_download_snapshot();
                    progress(PackProgress {
                        pack_id: plan.pack_id.clone(),
                        step_id: step.id.clone(),
                        step_index: idx + 1,
                        step_count,
                        phase: "writing".to_string(),
                        message: format!("Copying starter kit {label}"),
                        done_bytes: Some(written_bytes),
                        total_bytes: Some(total_bytes),
                        overall_done_bytes,
                        overall_total,
                        seconds_left,
                    });
                }

                merge_files(&mut record.files, written_paths);
                if !record.kits.contains(kit_id) {
                    record.kits.push(kit_id.clone());
                }
                record.complete = false;
                reg.packs.insert(plan.pack_id.clone(), record.clone());
                save_registry(&plan.data_dir, &reg)?;

                reports.push(StepReport {
                    step_id: step.id.clone(),
                    description: step.description.clone(),
                    outcome: StepOutcome::Applied,
                    detail: format!("Set up starter kit {label}."),
                });
            }

            StepKind::UseExistingModel {
                label,
                address,
                model,
            } => {
                record.existing_local_model = Some(ExistingLocalModel {
                    label: label.clone(),
                    address: address.clone(),
                    model: model.clone(),
                });
                record.complete = false;
                reg.packs.insert(plan.pack_id.clone(), record.clone());
                save_registry(&plan.data_dir, &reg)?;

                let (overall_done_bytes, overall_total, seconds_left) =
                    tracker.non_download_snapshot();
                let detail =
                    format!("Uses the model already answering on this computer: {label}");
                progress(PackProgress {
                    pack_id: plan.pack_id.clone(),
                    step_id: step.id.clone(),
                    step_index: idx + 1,
                    step_count,
                    phase: "done".to_string(),
                    message: detail.clone(),
                    done_bytes: Some(0),
                    total_bytes: Some(0),
                    overall_done_bytes,
                    overall_total,
                    seconds_left,
                });
                reports.push(StepReport {
                    step_id: step.id.clone(),
                    description: step.description.clone(),
                    outcome: StepOutcome::Applied,
                    detail,
                });
            }

            StepKind::RecordOnly => {
                let (overall_done_bytes, overall_total, seconds_left) =
                    tracker.non_download_snapshot();
                progress(PackProgress {
                    pack_id: plan.pack_id.clone(),
                    step_id: step.id.clone(),
                    step_index: idx + 1,
                    step_count,
                    phase: "done".to_string(),
                    message: "Marked pack as ready.".to_string(),
                    done_bytes: Some(0),
                    total_bytes: Some(0),
                    overall_done_bytes,
                    overall_total,
                    seconds_left,
                });
                reports.push(StepReport {
                    step_id: step.id.clone(),
                    description: step.description.clone(),
                    outcome: StepOutcome::Applied,
                    detail: "Pack is ready with nothing to download.".to_string(),
                });
            }
        }
    }

    record.complete = true;
    reg.packs.insert(plan.pack_id.clone(), record);
    save_registry(&plan.data_dir, &reg)?;

    Ok(ApplyReport {
        pack_id: plan.pack_id.clone(),
        completed: true,
        cancelled: false,
        steps: reports,
    })
}

fn is_cancelled(cancel: &Option<CancelToken>) -> bool {
    cancel.as_ref().is_some_and(CancelToken::is_cancelled)
}

fn record_existing_step_ownership(
    host: &dyn PackHost,
    plan: &PackPlan,
    step: &PackStep,
    record: &mut InstalledPackRecord,
) -> Result<(), PackError> {
    match &step.kind {
        StepKind::Engine { backend, .. } => {
            merge_files(&mut record.files, collect_runtime_files(&plan.data_dir));
            record.engine_backend = Some(backend.clone());
        }
        StepKind::Model { pick_id, .. } => {
            let catalog = host.model_catalog()?;
            if let Ok(entry) = eva_catalog::entry(&catalog, pick_id) {
                let files = expected_model_files(&entry, &plan.models_dir)?;
                merge_files(&mut record.files, files);
                record.model_id = Some(entry.id);
            }
        }
        StepKind::Kit { kit_id, .. } => {
            let kit = eva_kits::load_kit(kit_id).map_err(|err| PackError::Kit(err.to_string()))?;
            let files: Vec<PathBuf> = kit_expected_files(&plan.data_dir, &kit)?
                .into_iter()
                .map(|(p, _)| p)
                .collect();
            merge_files(&mut record.files, files);
            if !record.kits.contains(kit_id) {
                record.kits.push(kit_id.clone());
            }
        }
        StepKind::UseExistingModel {
            label,
            address,
            model,
        } => {
            record.existing_local_model = Some(ExistingLocalModel {
                label: label.clone(),
                address: address.clone(),
                model: model.clone(),
            });
        }
        StepKind::RecordOnly => {}
    }
    Ok(())
}

fn clear_runtime_installed_markers(data_dir: &Path) {
    let runtime_root = data_dir.join("runtime");
    let mut files = Vec::new();
    walk_regular_files(&runtime_root, &mut files);
    for file in files {
        if file
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.ends_with(".installed"))
        {
            let _ = fs::remove_file(file);
        }
    }
}

fn expected_model_files(entry: &CatalogEntry, models_dir: &Path) -> Result<Vec<PathBuf>, PackError> {
    let folder = destination(entry, models_dir).map_err(|err| PackError::Catalog(err.to_string()))?;
    let mut out = Vec::with_capacity(entry.files.len());
    for file in &entry.files {
        out.push(folder.join(&file.name));
    }
    Ok(out)
}

fn collect_runtime_files(data_dir: &Path) -> Vec<PathBuf> {
    let runtime_root = data_dir.join("runtime");
    let mut out = Vec::new();
    walk_regular_files(&runtime_root, &mut out);
    out
}

fn walk_regular_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            walk_regular_files(&path, out);
        } else if meta.is_file() {
            out.push(path);
        }
    }
}

fn merge_files(dest: &mut Vec<PathBuf>, incoming: Vec<PathBuf>) {
    let mut seen: BTreeSet<PathBuf> = dest.iter().map(|p| normalize_path(p)).collect();
    for path in incoming {
        let norm = normalize_path(&path);
        if seen.insert(norm) {
            dest.push(path);
        }
    }
}

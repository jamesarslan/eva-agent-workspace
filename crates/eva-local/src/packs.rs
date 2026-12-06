//! Pack listing, planning, background setup jobs, and safe removal backed by `eva-packs`.
//!
//! All `GET`-equivalent functions (`packs_with`, `pack_plan_with`, `PackJobManager::status`)
//! read local state only and never perform network fetches. Downloads happen exclusively inside
//! [`eva_packs::apply_pack`] through the libraries' verified download paths.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

use eva_hardware::HardwareInfo;
use eva_packs::{
    apply_pack, format_bytes, get_pack, list_packs, load_registry, plan_pack, remove_pack,
    CancelToken, ExistingLocalModel, LocalModelOutcome, Pack, PackError, PackHost, PackOptions,
    PackPlan, PackProgress, PackState, PackStatus, PackStep, RemoveReport, TotalBytes,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{checked_at_now, LocalError};

/// Installation state of a pack on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LocalPackStatus {
    NotSetUp,
    PartlySetUp { missing: Vec<String> },
    Ready,
}

impl From<PackStatus> for LocalPackStatus {
    fn from(status: PackStatus) -> Self {
        match status {
            PackStatus::NotSetUp => Self::NotSetUp,
            PackStatus::PartlySetUp { missing } => Self::PartlySetUp { missing },
            PackStatus::Ready => Self::Ready,
        }
    }
}

/// Local model choice (or plain reason nothing fits) for a pack on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LocalPackModel {
    NotNeeded,
    Selected {
        pick_id: String,
        label: String,
        reason: String,
    },
    NoFit {
        reason: String,
        can_run_without_local_model: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offer: Option<String>,
    },
    ExistingServer {
        label: String,
        address: String,
        model: String,
        note: String,
    },
    SkippedByChoice,
}

impl From<LocalModelOutcome> for LocalPackModel {
    fn from(outcome: LocalModelOutcome) -> Self {
        match outcome {
            LocalModelOutcome::NotNeeded => Self::NotNeeded,
            LocalModelOutcome::Selected {
                pick_id,
                label,
                fit_note,
            } => Self::Selected {
                pick_id,
                label,
                reason: fit_note,
            },
            LocalModelOutcome::NoFit {
                reason,
                can_run_without_local_model,
                offer,
            } => Self::NoFit {
                reason,
                can_run_without_local_model,
                offer,
            },
            LocalModelOutcome::ExistingServer {
                label,
                address,
                model,
                note,
            } => Self::ExistingServer {
                label,
                address,
                model,
                note,
            },
            LocalModelOutcome::SkippedByChoice => Self::SkippedByChoice,
        }
    }
}

/// One pack entry returned by `GET /api/local/packs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalPack {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub needs: Vec<String>,
    pub status: LocalPackStatus,
    pub download_bytes: u64,
    pub disk_bytes: u64,
    pub local_model: LocalPackModel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
}

/// Canonical JSON answer for `GET /api/local/packs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacksReport {
    pub checked_at: String,
    pub packs: Vec<LocalPack>,
}

/// One ordered step in [`PackPlanReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalPackStep {
    pub id: String,
    pub description: String,
    pub download_bytes: u64,
    pub disk_bytes: u64,
    pub done: bool,
}

impl From<PackStep> for LocalPackStep {
    fn from(step: PackStep) -> Self {
        Self {
            id: step.id,
            description: step.description,
            download_bytes: step.download_bytes,
            disk_bytes: step.disk_bytes,
            done: step.done,
        }
    }
}

/// Canonical JSON answer for `GET /api/local/packs/{id}/plan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackPlanReport {
    pub checked_at: String,
    pub pack_id: String,
    pub pack_name: String,
    pub steps: Vec<LocalPackStep>,
    pub total_download_bytes: u64,
    pub total_disk_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_disk_bytes: Option<u64>,
    pub local_model: LocalPackModel,
    pub can_apply: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
    pub suggested_plugins: Vec<String>,
    pub optional_services: Vec<String>,
}

/// Lifecycle state of an in-memory background pack setup job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackJobState {
    Waiting,
    Running,
    Done,
    Stopped,
    Failed,
}

impl PackJobState {
    /// Returns `true` while the job is still queued or running.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Waiting | Self::Running)
    }
}

/// Canonical JSON answer for `POST /api/local/packs/{id}/setup`,
/// `GET /api/local/packs/jobs/{job}`, and `POST /api/local/packs/jobs/{job}/stop`.
///
/// In JSON, `overall_total_bytes` is omitted when the total download size is not known ahead of
/// time (`overall_total_known == false`), and `seconds_left` is omitted until at least five
/// seconds of download have been measured at a steady rate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackJobReport {
    pub checked_at: String,
    pub job_id: String,
    pub pack_id: String,
    pub pack_name: String,
    pub state: PackJobState,
    pub cancel_requested: bool,
    pub current_step: String,
    pub step_index: usize,
    pub step_count: usize,
    pub phase: String,
    pub message: String,
    pub current_done_bytes: u64,
    pub current_total_bytes: u64,
    pub overall_done_bytes: u64,
    pub overall_total_bytes: u64,
    pub overall_total_known: bool,
    pub progress_text: String,
    pub seconds_left: Option<u64>,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct PackJobReportWire {
    checked_at: String,
    job_id: String,
    pack_id: String,
    pack_name: String,
    state: PackJobState,
    cancel_requested: bool,
    current_step: String,
    step_index: usize,
    step_count: usize,
    phase: String,
    message: String,
    current_done_bytes: u64,
    current_total_bytes: u64,
    overall_done_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    overall_total_bytes: Option<u64>,
    #[serde(default)]
    progress_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seconds_left: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl Serialize for PackJobReport {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let wire = PackJobReportWire {
            checked_at: self.checked_at.clone(),
            job_id: self.job_id.clone(),
            pack_id: self.pack_id.clone(),
            pack_name: self.pack_name.clone(),
            state: self.state,
            cancel_requested: self.cancel_requested,
            current_step: self.current_step.clone(),
            step_index: self.step_index,
            step_count: self.step_count,
            phase: self.phase.clone(),
            message: self.message.clone(),
            current_done_bytes: self.current_done_bytes,
            current_total_bytes: self.current_total_bytes,
            overall_done_bytes: self.overall_done_bytes,
            overall_total_bytes: self.overall_total_known.then_some(self.overall_total_bytes),
            progress_text: self.progress_text.clone(),
            seconds_left: self.seconds_left,
            error: self.error.clone(),
        };
        wire.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for PackJobReport {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = PackJobReportWire::deserialize(deserializer)?;
        Ok(Self {
            checked_at: wire.checked_at,
            job_id: wire.job_id,
            pack_id: wire.pack_id,
            pack_name: wire.pack_name,
            state: wire.state,
            cancel_requested: wire.cancel_requested,
            current_step: wire.current_step,
            step_index: wire.step_index,
            step_count: wire.step_count,
            phase: wire.phase,
            message: wire.message,
            current_done_bytes: wire.current_done_bytes,
            current_total_bytes: wire.current_total_bytes,
            overall_done_bytes: wire.overall_done_bytes,
            overall_total_bytes: wire.overall_total_bytes.unwrap_or(0),
            overall_total_known: wire.overall_total_bytes.is_some(),
            progress_text: wire.progress_text,
            seconds_left: wire.seconds_left,
            error: wire.error,
        })
    }
}

/// Identifier and display name of a pack that still references a shared file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalPackRef {
    pub id: String,
    pub name: String,
}

/// One shared file kept during pack removal, together with the packs that still use it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalKeptSharedFile {
    pub file: String,
    pub used_by: Vec<LocalPackRef>,
}

/// Canonical JSON answer for `DELETE /api/local/packs/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackRemoveReport {
    pub checked_at: String,
    pub pack_id: String,
    pub was_installed: bool,
    pub removed_files: Vec<String>,
    pub kept_shared_files: Vec<String>,
    #[serde(default)]
    pub kept_shared: Vec<LocalKeptSharedFile>,
}

impl From<RemoveReport> for PackRemoveReport {
    fn from(report: RemoveReport) -> Self {
        Self {
            checked_at: checked_at_now(),
            pack_id: report.pack_id,
            was_installed: report.was_installed,
            removed_files: report
                .removed_files
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            kept_shared_files: report
                .kept_shared_files
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            kept_shared: report
                .kept_shared
                .into_iter()
                .map(|entry| LocalKeptSharedFile {
                    file: entry.file.to_string_lossy().into_owned(),
                    used_by: entry
                        .used_by
                        .into_iter()
                        .map(|r| LocalPackRef {
                            id: r.id,
                            name: r.name,
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

/// Return the plain-word "what it needs" phrases defined on [`Pack`] in `eva-packs`.
pub fn plain_pack_needs(pack: &Pack) -> Vec<String> {
    pack.needs.clone()
}

/// Optional caller context for listing, planning, or setting up packs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackSetupContext {
    /// A local model server already answering on this computer, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing_local_model: Option<ExistingLocalModel>,
    /// When `true`, download the pack's own local model even if an existing server answers.
    #[serde(default)]
    pub force_own_model: bool,
    /// Whether a paid model account lane is configured (`None` preserves legacy default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_paid_lane: Option<bool>,
}

fn local_pack_from_state(row: PackState) -> LocalPack {
    let needs = plain_pack_needs(&row.pack);
    LocalPack {
        id: row.pack.id,
        name: row.pack.name,
        summary: row.pack.summary,
        needs,
        status: row.status.into(),
        download_bytes: row.download_bytes,
        disk_bytes: row.disk_bytes,
        local_model: row.local_model.into(),
        refusal: row.refusal,
    }
}

fn plan_report_from_plan(plan: PackPlan) -> PackPlanReport {
    let can_apply = plan.can_apply();
    PackPlanReport {
        checked_at: checked_at_now(),
        pack_id: plan.pack_id,
        pack_name: plan.pack_name,
        steps: plan.steps.into_iter().map(LocalPackStep::from).collect(),
        total_download_bytes: plan.total_download_bytes,
        total_disk_bytes: plan.total_disk_bytes,
        free_disk_bytes: plan.free_disk_bytes,
        local_model: plan.local_model.into(),
        can_apply,
        refusal: plan.refusal,
        suggested_plugins: plan.suggested_plugins,
        optional_services: plan.optional_services,
    }
}

/// List every built-in pack with its local status and download size. Never fetches from the network.
pub fn packs_with(
    host: &dyn PackHost,
    hardware: &HardwareInfo,
    opts: &PackOptions,
) -> Result<PacksReport, LocalError> {
    let rows = list_packs(host, hardware, opts)?;
    Ok(PacksReport {
        checked_at: checked_at_now(),
        packs: rows.into_iter().map(local_pack_from_state).collect(),
    })
}

/// Build the setup plan for one pack on this computer. Never fetches from the network.
pub fn pack_plan_with(
    host: &dyn PackHost,
    pack_id: &str,
    hardware: &HardwareInfo,
    opts: &PackOptions,
) -> Result<PackPlanReport, LocalError> {
    let pack = get_pack(pack_id).ok_or_else(|| {
        LocalError::NotFound(format!("Unknown pack '{pack_id}'."))
    })?;
    let plan = plan_pack(host, &pack, hardware, opts)?;
    Ok(plan_report_from_plan(plan))
}

/// Remove a pack from `data_dir/packs.json` and delete only unshared files.
pub fn remove_pack_with(data_dir: &Path, pack_id: &str) -> Result<PackRemoveReport, LocalError> {
    let reg = load_registry(data_dir)?;
    if get_pack(pack_id).is_none() && !reg.packs.contains_key(pack_id) {
        return Err(LocalError::NotFound(format!("Unknown pack '{pack_id}'.")));
    }
    let report = remove_pack(data_dir, pack_id)?;
    Ok(report.into())
}

// ---------------------------------------------------------------------------
// In-memory background setup job manager (one job at a time)
// ---------------------------------------------------------------------------

fn format_progress_text(
    state: PackJobState,
    step_id: &str,
    phase: &str,
    message: &str,
    overall_done: u64,
    overall_total_known: bool,
    overall_total: u64,
) -> String {
    match state {
        PackJobState::Waiting => "Starting pack setup.".to_string(),
        PackJobState::Done => "Pack setup finished.".to_string(),
        PackJobState::Stopped => "Pack setup was stopped.".to_string(),
        PackJobState::Failed => {
            if message.is_empty() {
                "Pack setup failed.".to_string()
            } else {
                message.to_string()
            }
        }
        PackJobState::Running => {
            let subject = if step_id == "engine" {
                "the local model runner"
            } else if step_id.starts_with("model:") {
                "the model"
            } else if step_id.starts_with("kit:") {
                "starter kit files"
            } else if step_id == "existing-model" {
                "the local model already answering"
            } else {
                "pack files"
            };
            match phase {
                "download" | "downloading" => {
                    if overall_total_known && overall_total > 0 {
                        format!(
                            "Downloading {subject}: {} of {}",
                            format_bytes(overall_done),
                            format_bytes(overall_total)
                        )
                    } else {
                        format!(
                            "Downloading {subject}: {} downloaded (total size unknown)",
                            format_bytes(overall_done)
                        )
                    }
                }
                "extract" => format!("Unpacking {subject}."),
                "checking" | "detect" | "verifying" => format!("Checking {subject}."),
                "writing" => format!("Copying {subject}."),
                "already_done" => {
                    if message.is_empty() {
                        "Already up to date.".to_string()
                    } else {
                        message.to_string()
                    }
                }
                _ => {
                    if message.is_empty() {
                        "Setting up pack.".to_string()
                    } else {
                        message.to_string()
                    }
                }
            }
        }
    }
}

#[derive(Debug)]
struct JobEntry {
    job_id: String,
    pack_id: String,
    pack_name: String,
    state: PackJobState,
    cancel: CancelToken,
    cancel_requested: bool,
    step_descriptions: Vec<String>,
    step_planned_downloads: Vec<u64>,
    current_step_id: String,
    current_step: String,
    step_index: usize,
    step_count: usize,
    phase: String,
    message: String,
    current_done_bytes: u64,
    current_total_bytes: u64,
    overall_done_bytes: u64,
    overall_total_bytes: u64,
    overall_total_known: bool,
    progress_text: String,
    seconds_left: Option<u64>,
    error: Option<String>,
}

impl JobEntry {
    fn snapshot(&self) -> PackJobReport {
        PackJobReport {
            checked_at: checked_at_now(),
            job_id: self.job_id.clone(),
            pack_id: self.pack_id.clone(),
            pack_name: self.pack_name.clone(),
            state: self.state,
            cancel_requested: self.cancel_requested,
            current_step: self.current_step.clone(),
            step_index: self.step_index,
            step_count: self.step_count,
            phase: self.phase.clone(),
            message: self.message.clone(),
            current_done_bytes: self.current_done_bytes,
            current_total_bytes: self.current_total_bytes,
            overall_done_bytes: self.overall_done_bytes,
            overall_total_bytes: self.overall_total_bytes,
            overall_total_known: self.overall_total_known,
            progress_text: self.progress_text.clone(),
            seconds_left: self.seconds_left,
            error: self.error.clone(),
        }
    }

    fn apply_progress(&mut self, ev: PackProgress) {
        if self.state == PackJobState::Waiting {
            self.state = PackJobState::Running;
        }
        let idx_zero = ev.step_index.saturating_sub(1);
        if idx_zero < self.step_descriptions.len() {
            self.current_step = self.step_descriptions[idx_zero].clone();
        } else if !ev.message.is_empty() {
            self.current_step = ev.message.clone();
        }
        self.current_step_id = ev.step_id;
        self.step_index = ev.step_index;
        self.step_count = ev.step_count;
        self.phase = ev.phase;
        self.message = ev.message;

        let step_planned = self
            .step_planned_downloads
            .get(idx_zero)
            .copied()
            .unwrap_or(0);
        self.current_done_bytes = ev.done_bytes.unwrap_or(0);
        self.current_total_bytes = ev.total_bytes.unwrap_or(step_planned);

        self.overall_done_bytes = self.overall_done_bytes.max(ev.overall_done_bytes);
        match ev.overall_total {
            TotalBytes::Known(total) => {
                if self.overall_total_known {
                    self.overall_total_bytes = total;
                }
            }
            TotalBytes::Unknown => {
                self.overall_total_known = false;
                self.overall_total_bytes = 0;
            }
        }
        self.seconds_left = ev.seconds_left;
        self.progress_text = format_progress_text(
            self.state,
            &self.current_step_id,
            &self.phase,
            &self.message,
            self.overall_done_bytes,
            self.overall_total_known,
            self.overall_total_bytes,
        );
    }
}

#[derive(Debug, Default)]
struct PackJobsState {
    next_seq: u64,
    active_job_id: Option<String>,
    jobs: HashMap<String, JobEntry>,
}

/// Panic-safe guard ensuring `active_job_id` is always cleared when a worker thread exits.
struct ActiveJobGuard {
    state: Arc<Mutex<PackJobsState>>,
    job_id: String,
}

impl Drop for ActiveJobGuard {
    fn drop(&mut self) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.jobs.get_mut(&self.job_id) {
            if entry.state.is_active() {
                entry.state = PackJobState::Failed;
                entry.phase = "failed".to_string();
                let msg = "Pack setup stopped unexpectedly.".to_string();
                entry.message = msg.clone();
                entry.error = Some(msg);
            }
        }
        if guard.active_job_id.as_deref() == Some(self.job_id.as_str()) {
            guard.active_job_id = None;
        }
    }
}

/// In-memory manager for background pack setup jobs.
///
/// Enforces at most one active setup job at a time. Jobs are held only in memory: after a
/// daemon restart, previous job identifiers are no longer known and any half-finished pack
/// simply shows as `partly_set_up` via `packs.json`.
pub struct PackJobManager {
    host: Arc<dyn PackHost + Send + Sync>,
    data_dir: PathBuf,
    models_dir: PathBuf,
    state: Arc<Mutex<PackJobsState>>,
}

impl std::fmt::Debug for PackJobManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackJobManager")
            .field("data_dir", &self.data_dir)
            .field("models_dir", &self.models_dir)
            .finish()
    }
}

impl PackJobManager {
    /// Create a job manager using the given [`PackHost`] and folders.
    pub fn new(
        host: Arc<dyn PackHost + Send + Sync>,
        data_dir: impl Into<PathBuf>,
        models_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            host,
            data_dir: data_dir.into(),
            models_dir: models_dir.into(),
            state: Arc::new(Mutex::new(PackJobsState::default())),
        }
    }

    /// Data folder where `packs.json`, `runtime/`, and `kits/` live.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Models folder where downloaded local model files are stored.
    pub fn models_dir(&self) -> &Path {
        &self.models_dir
    }

    /// Default [`PackOptions`] for this manager's folders.
    pub fn options(&self, without_local_model: bool) -> PackOptions {
        self.options_with_context(without_local_model, &PackSetupContext::default())
    }

    /// Build [`PackOptions`] applying caller context (existing local model server, paid lane).
    pub fn options_with_context(
        &self,
        without_local_model: bool,
        ctx: &PackSetupContext,
    ) -> PackOptions {
        PackOptions {
            data_dir: self.data_dir.clone(),
            models_dir: self.models_dir.clone(),
            without_local_model,
            existing_local_model: ctx.existing_local_model.clone(),
            force_own_model: ctx.force_own_model,
            has_paid_lane: ctx.has_paid_lane,
        }
    }

    /// List all packs with their current local status. Never fetches from the network.
    pub fn list(&self, hardware: &HardwareInfo) -> Result<PacksReport, LocalError> {
        self.list_with_context(hardware, &PackSetupContext::default())
    }

    /// List all packs with caller context (existing local model server, paid lane).
    pub fn list_with_context(
        &self,
        hardware: &HardwareInfo,
        ctx: &PackSetupContext,
    ) -> Result<PacksReport, LocalError> {
        packs_with(
            self.host.as_ref(),
            hardware,
            &self.options_with_context(false, ctx),
        )
    }

    /// Plan one pack for this computer. Never fetches from the network.
    pub fn plan(
        &self,
        pack_id: &str,
        hardware: &HardwareInfo,
        without_local_model: bool,
    ) -> Result<PackPlanReport, LocalError> {
        self.plan_with_context(
            pack_id,
            hardware,
            without_local_model,
            &PackSetupContext::default(),
        )
    }

    /// Plan one pack with caller context (existing local model server, paid lane).
    pub fn plan_with_context(
        &self,
        pack_id: &str,
        hardware: &HardwareInfo,
        without_local_model: bool,
        ctx: &PackSetupContext,
    ) -> Result<PackPlanReport, LocalError> {
        pack_plan_with(
            self.host.as_ref(),
            pack_id,
            hardware,
            &self.options_with_context(without_local_model, ctx),
        )
    }

    /// Returns `true` if a background setup job is currently waiting or running.
    pub fn is_active(&self) -> bool {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .active_job_id
            .as_deref()
            .and_then(|id| guard.jobs.get(id))
            .is_some_and(|job| job.state.is_active())
    }

    /// Start setting up `pack_id` in the background and return the initial job snapshot at once.
    ///
    /// Returns [`LocalError::Conflict`] if another setup job is already running,
    /// [`LocalError::NotFound`] if `pack_id` is unknown, or [`LocalError::BadRequest`] if the
    /// plan cannot be applied on this computer.
    pub fn start(
        &self,
        pack_id: &str,
        hardware: &HardwareInfo,
        without_local_model: bool,
    ) -> Result<PackJobReport, LocalError> {
        self.start_with_context(
            pack_id,
            hardware,
            without_local_model,
            &PackSetupContext::default(),
        )
    }

    /// Start setting up `pack_id` in the background with caller context (existing local model
    /// server, force own model, paid lane) and return the initial job snapshot at once.
    pub fn start_with_context(
        &self,
        pack_id: &str,
        hardware: &HardwareInfo,
        without_local_model: bool,
        ctx: &PackSetupContext,
    ) -> Result<PackJobReport, LocalError> {
        let pack = get_pack(pack_id)
            .ok_or_else(|| LocalError::NotFound(format!("Unknown pack '{pack_id}'.")))?;

        // Check active job before planning so concurrent callers fail fast with 409.
        {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard
                .active_job_id
                .as_deref()
                .and_then(|id| guard.jobs.get(id))
                .is_some_and(|job| job.state.is_active())
            {
                return Err(LocalError::Conflict(
                    "Another pack setup is already running. Wait for it to finish or stop it first."
                        .to_string(),
                ));
            }
        }

        let plan = plan_pack(
            self.host.as_ref(),
            &pack,
            hardware,
            &self.options_with_context(without_local_model, ctx),
        )?;
        if let Some(reason) = plan.refusal.clone() {
            return Err(LocalError::BadRequest(reason));
        }

        let cancel = CancelToken::new();
        let step_descriptions: Vec<String> =
            plan.steps.iter().map(|s| s.description.clone()).collect();
        let step_planned_downloads: Vec<u64> = plan
            .steps
            .iter()
            .map(|s| if s.done { 0 } else { s.download_bytes })
            .collect();
        let initial_step_ref = plan.steps.iter().find(|s| !s.done).or_else(|| plan.steps.first());
        let initial_step_id = initial_step_ref
            .map(|s| s.id.clone())
            .unwrap_or_default();
        let initial_step = initial_step_ref
            .map(|s| s.description.clone())
            .unwrap_or_else(|| "Preparing pack setup.".to_string());
        let step_count = plan.steps.len();
        let overall_total_known = !plan.total_download_unknown;
        let overall_total_bytes = if overall_total_known {
            plan.total_download_bytes
        } else {
            0
        };

        let (job_id, initial_report) = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard
                .active_job_id
                .as_deref()
                .and_then(|id| guard.jobs.get(id))
                .is_some_and(|job| job.state.is_active())
            {
                return Err(LocalError::Conflict(
                    "Another pack setup is already running. Wait for it to finish or stop it first."
                        .to_string(),
                ));
            }
            guard.next_seq = guard.next_seq.saturating_add(1);
            let job_id = format!("pack-job-{}", guard.next_seq);
            let entry = JobEntry {
                job_id: job_id.clone(),
                pack_id: plan.pack_id.clone(),
                pack_name: plan.pack_name.clone(),
                state: PackJobState::Waiting,
                cancel: cancel.clone(),
                cancel_requested: false,
                step_descriptions,
                step_planned_downloads,
                current_step_id: initial_step_id,
                current_step: initial_step,
                step_index: 0,
                step_count,
                phase: "waiting".to_string(),
                message: "Starting pack setup.".to_string(),
                current_done_bytes: 0,
                current_total_bytes: 0,
                overall_done_bytes: 0,
                overall_total_bytes,
                overall_total_known,
                progress_text: "Starting pack setup.".to_string(),
                seconds_left: None,
                error: None,
            };
            let report = entry.snapshot();
            guard.jobs.insert(job_id.clone(), entry);
            guard.active_job_id = Some(job_id.clone());
            (job_id, report)
        };

        let host = Arc::clone(&self.host);
        let shared_state = Arc::clone(&self.state);
        let worker_job_id = job_id.clone();

        let spawn_res = thread::Builder::new()
            .name(format!("eva-pack-{}", job_id))
            .spawn(move || {
                let _active_guard = ActiveJobGuard {
                    state: Arc::clone(&shared_state),
                    job_id: worker_job_id.clone(),
                };

                {
                    let mut guard = shared_state.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(entry) = guard.jobs.get_mut(&worker_job_id) {
                        if entry.state == PackJobState::Waiting {
                            entry.state = PackJobState::Running;
                            entry.phase = "running".to_string();
                        }
                    }
                }

                let progress_state = Arc::clone(&shared_state);
                let progress_job_id = worker_job_id.clone();
                let outcome = apply_pack(host.as_ref(), &plan, Some(cancel), |ev| {
                    let mut guard = progress_state.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(entry) = guard.jobs.get_mut(&progress_job_id) {
                        entry.apply_progress(ev);
                    }
                });

                let mut guard = shared_state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = guard.jobs.get_mut(&worker_job_id) {
                    match outcome {
                        Ok(report) if report.cancelled => {
                            entry.state = PackJobState::Stopped;
                            entry.phase = "stopped".to_string();
                            entry.message =
                                "Pack setup was stopped. Start it again to continue where it left off."
                                    .to_string();
                            entry.progress_text = "Pack setup was stopped.".to_string();
                            entry.seconds_left = None;
                            entry.error = None;
                        }
                        Ok(report) if report.completed => {
                            entry.state = PackJobState::Done;
                            entry.phase = "done".to_string();
                            entry.message = "Pack setup finished.".to_string();
                            entry.progress_text = "Pack setup finished.".to_string();
                            entry.seconds_left = None;
                            entry.step_index = entry.step_count;
                            entry.current_done_bytes = entry.current_total_bytes;
                            if entry.overall_total_known {
                                entry.overall_done_bytes = entry.overall_total_bytes;
                            }
                            entry.error = None;
                        }
                        Ok(_) => {
                            entry.state = PackJobState::Stopped;
                            entry.phase = "stopped".to_string();
                            entry.message =
                                "Pack setup did not finish. Start it again to continue."
                                    .to_string();
                            entry.progress_text = "Pack setup was stopped.".to_string();
                            entry.seconds_left = None;
                            entry.error = None;
                        }
                        Err(PackError::Cancelled) => {
                            entry.state = PackJobState::Stopped;
                            entry.phase = "stopped".to_string();
                            entry.message =
                                "Pack setup was stopped. Start it again to continue where it left off."
                                    .to_string();
                            entry.progress_text = "Pack setup was stopped.".to_string();
                            entry.seconds_left = None;
                            entry.error = None;
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            entry.state = PackJobState::Failed;
                            entry.phase = "failed".to_string();
                            entry.message = msg.clone();
                            entry.progress_text = msg.clone();
                            entry.seconds_left = None;
                            entry.error = Some(msg);
                        }
                    }
                }
                if guard.active_job_id.as_deref() == Some(worker_job_id.as_str()) {
                    guard.active_job_id = None;
                }
            });

        if let Err(err) = spawn_res {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.jobs.get_mut(&job_id) {
                let msg = format!("Could not start background pack setup: {err}");
                entry.state = PackJobState::Failed;
                entry.phase = "failed".to_string();
                entry.message = msg.clone();
                entry.error = Some(msg);
            }
            if guard.active_job_id.as_deref() == Some(job_id.as_str()) {
                guard.active_job_id = None;
            }
            return Err(LocalError::Packs(PackError::Io(format!(
                "Could not start background pack setup: {err}"
            ))));
        }

        Ok(initial_report)
    }

    /// Return the latest snapshot for `job_id`, or [`LocalError::NotFound`] if unknown.
    pub fn status(&self, job_id: &str) -> Result<PackJobReport, LocalError> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .jobs
            .get(job_id)
            .map(JobEntry::snapshot)
            .ok_or_else(|| LocalError::NotFound(format!("Unknown pack setup job '{job_id}'.")))
    }

    /// Request cooperative cancellation of `job_id` and return its current snapshot.
    pub fn stop(&self, job_id: &str) -> Result<PackJobReport, LocalError> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard
            .jobs
            .get_mut(job_id)
            .ok_or_else(|| LocalError::NotFound(format!("Unknown pack setup job '{job_id}'.")))?;
        if entry.state.is_active() {
            entry.cancel_requested = true;
            entry.cancel.cancel();
        }
        Ok(entry.snapshot())
    }

    /// Remove a pack, refusing with [`LocalError::Conflict`] while a setup job is active.
    pub fn remove_pack(&self, pack_id: &str) -> Result<PackRemoveReport, LocalError> {
        if self.is_active() {
            return Err(LocalError::Conflict(
                "A pack setup is currently running. Wait for it to finish or stop it before removing a pack."
                    .to_string(),
            ));
        }
        remove_pack_with(&self.data_dir, pack_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeMap;
    use std::io::{self, Cursor, Read};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use eva_catalog::{
        Backend as CatBackend, Catalog, CatalogEntry, CatalogFile, CatalogFs, CatalogMemoryModel,
        CatalogMeta, CatalogSettings, DiskSpace, DownloadRegistry, FileRole, HttpClient, HttpError,
        HttpStream, KvPrecision, RealFs, Status, ToolCalling,
    };
    use eva_engines::{
        Asset, AssetCatalog, Backend as EngineBackend, CommandOutput, EngineError, EngineHost,
        System, LLAMA_REPO, LLAMA_TAG, LLAMA_TARGET,
    };
    use eva_hardware::{
        Backend as HwBackend, GpuInfo, GpuSource, GpuVendor, MemoryKind, OsKind, SCHEMA_VERSION,
    };

    fn crc32(data: &[u8]) -> u32 {
        let mut crc: u32 = 0xFFFF_FFFF;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                if crc & 1 != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for &(name, data) in entries {
            let name_bytes = name.as_bytes();
            let offset = out.len() as u32;
            let crc = crc32(data);
            let size = data.len() as u32;
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(data);

            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }
        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        let count = entries.len() as u16;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn sha256_hex(input: &[u8]) -> String {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let bit_len = (input.len() as u64).wrapping_mul(8);
        let mut msg = input.to_vec();
        msg.push(0x80);
        while (msg.len() % 64) != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());
        for chunk in msg.chunks_exact(64) {
            let mut w = [0u32; 64];
            for i in 0..16 {
                w[i] = u32::from_be_bytes([
                    chunk[i * 4],
                    chunk[i * 4 + 1],
                    chunk[i * 4 + 2],
                    chunk[i * 4 + 3],
                ]);
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ ((!e) & g);
                let t1 = hh
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let t2 = s0.wrapping_add(maj);
                hh = g;
                g = f;
                f = e;
                e = d.wrapping_add(t1);
                d = c;
                c = b;
                b = a;
                a = t1.wrapping_add(t2);
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
            h[5] = h[5].wrapping_add(f);
            h[6] = h[6].wrapping_add(g);
            h[7] = h[7].wrapping_add(hh);
        }
        let mut hex = String::with_capacity(64);
        for word in h {
            hex.push_str(&format!("{word:08x}"));
        }
        hex
    }

    fn hw_gpu_16gb() -> HardwareInfo {
        HardwareInfo {
            schema: SCHEMA_VERSION,
            os: OsKind::Linux,
            arch: "x86_64".to_string(),
            cpu: "Generic Desktop CPU".to_string(),
            cpu_cores: 12,
            ram_gib: 32.0,
            ram_free_gib: 24.0,
            unified: false,
            gpus: vec![GpuInfo::new(
                GpuVendor::Nvidia,
                "Sample 16 GB Card",
                Some(16.0),
                Some(15.2),
                GpuSource::NvidiaSmi,
                None,
                Some("560.0".to_string()),
            )],
            primary: Some(0),
            gpu_vendor: GpuVendor::Nvidia,
            backend: HwBackend::Cuda,
            memory_kind: MemoryKind::Vram,
            memory_gib: Some(16.0),
            free_gib: Some(15.2),
            working_set_gib: None,
            working_set_source: None,
            label: "Sample 16 GB Card".to_string(),
            unknown: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn hw_tiny_4gb() -> HardwareInfo {
        HardwareInfo {
            schema: SCHEMA_VERSION,
            os: OsKind::Linux,
            arch: "x86_64".to_string(),
            cpu: "Tiny CPU".to_string(),
            cpu_cores: 2,
            ram_gib: 4.0,
            ram_free_gib: 2.5,
            unified: false,
            gpus: Vec::new(),
            primary: None,
            gpu_vendor: GpuVendor::None,
            backend: HwBackend::Cpu,
            memory_kind: MemoryKind::Ram,
            memory_gib: Some(4.0),
            free_gib: Some(2.5),
            working_set_gib: None,
            working_set_source: None,
            label: "4 GiB RAM, CPU only".to_string(),
            unknown: Vec::new(),
            notes: Vec::new(),
        }
    }

    struct FakeDiskSpace {
        free: u64,
    }

    impl DiskSpace for FakeDiskSpace {
        fn free_bytes(&self, _folder: &Path) -> io::Result<u64> {
            Ok(self.free)
        }
    }

    struct ThrottledReader {
        inner: Cursor<Vec<u8>>,
        chunk_delay: Duration,
        chunk_size: usize,
        release_gate: Option<Arc<AtomicBool>>,
    }

    impl Read for ThrottledReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if let Some(ref gate) = self.release_gate {
                while !gate.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(5));
                }
            }
            if !self.chunk_delay.is_zero() {
                thread::sleep(self.chunk_delay);
            }
            let max_len = buf.len().min(self.chunk_size.max(1));
            self.inner.read(&mut buf[..max_len])
        }
    }

    struct FakeHttpClient {
        responses: HashMap<String, Vec<u8>>,
        total_calls: AtomicUsize,
        chunk_delay: Mutex<Duration>,
        chunk_size: AtomicUsize,
        gate_on_model: Option<Arc<AtomicBool>>,
    }

    impl FakeHttpClient {
        fn new() -> Self {
            Self {
                responses: HashMap::new(),
                total_calls: AtomicUsize::new(0),
                chunk_delay: Mutex::new(Duration::ZERO),
                chunk_size: AtomicUsize::new(1024 * 1024),
                gate_on_model: None,
            }
        }

        fn insert(&mut self, url: impl Into<String>, body: Vec<u8>) {
            self.responses.insert(url.into(), body);
        }

        fn calls(&self) -> usize {
            self.total_calls.load(Ordering::SeqCst)
        }
    }

    impl HttpClient for FakeHttpClient {
        fn get(
            &self,
            url: &str,
            headers: &[(String, String)],
            _timeout: Duration,
        ) -> Result<HttpStream, HttpError> {
            self.total_calls.fetch_add(1, Ordering::SeqCst);
            let Some(data) = self.responses.get(url) else {
                return Ok(HttpStream {
                    status: 404,
                    headers: BTreeMap::new(),
                    body: Box::new(Cursor::new(Vec::new())),
                });
            };
            let mut start = 0usize;
            for (k, v) in headers {
                if k.eq_ignore_ascii_case("range") {
                    if let Some(rest) = v.strip_prefix("bytes=") {
                        if let Some(from) = rest.strip_suffix('-') {
                            if let Ok(n) = from.parse::<usize>() {
                                start = n.min(data.len());
                            }
                        }
                    }
                }
            }
            let slice = data[start..].to_vec();
            let mut resp_headers = BTreeMap::new();
            resp_headers.insert("content-length".to_string(), slice.len().to_string());
            let status = if start > 0 { 206 } else { 200 };
            let delay = *self.chunk_delay.lock().unwrap();
            let chunk_size = self.chunk_size.load(Ordering::SeqCst);
            let gate = if url.contains("/resolve/main/") {
                self.gate_on_model.clone()
            } else {
                None
            };
            Ok(HttpStream {
                status,
                headers: resp_headers,
                body: Box::new(ThrottledReader {
                    inner: Cursor::new(slice),
                    chunk_delay: delay,
                    chunk_size,
                    release_gate: gate,
                }),
            })
        }
    }

    struct FakeEngineHost {
        free_bytes: u64,
        http: FakeHttpClient,
    }

    impl EngineHost for FakeEngineHost {
        fn system(&self) -> System {
            System::Linux
        }
        fn arch(&self) -> String {
            "x86_64".to_string()
        }
        fn which(&self, _program: &str) -> Option<PathBuf> {
            None
        }
        fn file_exists(&self, path: &Path) -> bool {
            path.is_file()
        }
        fn env_var(&self, _key: &str) -> Option<String> {
            None
        }
        fn run_command(
            &self,
            _program: &Path,
            _args: &[&str],
            _env: &[(&str, &str)],
            _timeout: Duration,
        ) -> io::Result<CommandOutput> {
            Ok(CommandOutput {
                status: 1,
                stdout: String::new(),
                stderr: "not found".to_string(),
            })
        }
        fn run_command_cancellable(
            &self,
            _program: &Path,
            _args: &[&str],
            _env: &[(&str, &str)],
            _cancel: Option<&CancelToken>,
        ) -> Result<i32, EngineError> {
            Ok(0)
        }
        fn linux_drm_root(&self) -> PathBuf {
            PathBuf::from("/nonexistent-drm-root-for-tests")
        }
        fn linux_find_vulkan_library(&self) -> bool {
            false
        }
        fn windows_display_adapters(&self) -> Vec<(String, String)> {
            Vec::new()
        }
        fn free_space(&self, _path: &Path) -> io::Result<u64> {
            Ok(self.free_bytes)
        }
        fn http_client(&self) -> &dyn HttpClient {
            &self.http
        }
    }

    struct FakePackHost {
        engine: FakeEngineHost,
        disk: FakeDiskSpace,
        fs: RealFs,
        model_catalog: Catalog,
        engine_catalog: AssetCatalog,
        registry: DownloadRegistry,
    }

    impl FakePackHost {
        fn new(model_bytes: Vec<u8>, gate_on_model: Option<Arc<AtomicBool>>) -> Self {
            let engine_zip = build_stored_zip(&[
                ("llama-server", b"#!/bin/sh\necho ok\n"),
                ("llama-server.exe", b"fake-exe"),
            ]);
            let engine_sha = sha256_hex(&engine_zip);
            let asset = Asset::new(
                LLAMA_REPO,
                LLAMA_TAG,
                "llama-test-cpu.zip",
                LLAMA_TARGET,
                engine_sha,
                engine_zip.len() as u64,
            );
            let engine_url = asset.download_url();

            let mut engine_catalog = AssetCatalog {
                llama: BTreeMap::new(),
                unsloth: BTreeMap::new(),
                strata: BTreeMap::new(),
            };
            engine_catalog
                .llama
                .insert((System::Linux, EngineBackend::Cpu), vec![asset.clone()]);
            engine_catalog
                .llama
                .insert((System::Linux, EngineBackend::Cuda), vec![asset]);

            let model_sha = sha256_hex(&model_bytes);
            let model_repo = "example/test-model";
            let model_file = "test-model.gguf";
            let model_url = format!(
                "{}/{model_repo}/resolve/main/{model_file}",
                eva_catalog::DEFAULT_HUB
            );

            let entry = CatalogEntry {
                id: "test-small".to_string(),
                model: "test-small".to_string(),
                label: "Test Small Model".to_string(),
                repo: model_repo.to_string(),
                revision: "main".to_string(),
                engine: "llama.cpp".to_string(),
                licence: "Apache-2.0".to_string(),
                licence_note: String::new(),
                backends: vec![CatBackend::Cpu, CatBackend::Cuda, CatBackend::Vulkan],
                min_memory_gib: 8.0,
                rank: 1,
                status: Status::Measured,
                tool_calling: ToolCalling::Good,
                why: "Synthetic test model.".to_string(),
                settings: CatalogSettings {
                    engine: "llama.cpp".to_string(),
                    kv: "q8_0".to_string(),
                    draft: false,
                    lora: false,
                    vision: false,
                    context: 32_768,
                    thinking: None,
                    engine_args: None,
                },
                kv: KvPrecision::Q8_0,
                extras: Vec::new(),
                files: vec![CatalogFile {
                    repo: model_repo.to_string(),
                    revision: "main".to_string(),
                    path: model_file.to_string(),
                    name: model_file.to_string(),
                    bytes: model_bytes.len() as u64,
                    sha256: Some(model_sha),
                    role: FileRole::Weights,
                }],
                download_bytes: model_bytes.len() as u64,
                resident_bytes: 5 * 1024 * 1024 * 1024,
                lora_bytes: 0,
                memory_model: CatalogMemoryModel::Measured { need_gib: 6.0 },
                drafter: Vec::new(),
                evidence: None,
                measured_on: None,
            };

            let mut http = FakeHttpClient::new();
            http.insert(engine_url, engine_zip);
            http.insert(model_url, model_bytes);
            http.gate_on_model = gate_on_model;

            Self {
                engine: FakeEngineHost {
                    free_bytes: 200 * 1024 * 1024 * 1024,
                    http,
                },
                disk: FakeDiskSpace {
                    free: 200 * 1024 * 1024 * 1024,
                },
                fs: RealFs,
                model_catalog: Catalog {
                    meta: CatalogMeta {
                        schema: 1,
                        updated: "2026-01-01".to_string(),
                        engine_build: LLAMA_TAG.to_string(),
                    },
                    entries: vec![entry],
                },
                engine_catalog,
                registry: DownloadRegistry::new(),
            }
        }

        fn http_calls(&self) -> usize {
            self.engine.http.calls()
        }
    }

    impl PackHost for FakePackHost {
        fn engine_host(&self) -> &dyn EngineHost {
            &self.engine
        }
        fn http_client(&self) -> &dyn HttpClient {
            &self.engine.http
        }
        fn disk_space(&self) -> &dyn DiskSpace {
            &self.disk
        }
        fn catalog_fs(&self) -> &dyn CatalogFs {
            &self.fs
        }
        fn model_catalog(&self) -> Result<Catalog, PackError> {
            Ok(self.model_catalog.clone())
        }
        fn engine_catalog(&self) -> AssetCatalog {
            self.engine_catalog.clone()
        }
        fn download_registry(&self) -> Option<&DownloadRegistry> {
            Some(&self.registry)
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "eva-local-packs-{tag}-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wait_for_terminal(mgr: &PackJobManager, job_id: &str) -> PackJobReport {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = mgr.status(job_id).unwrap();
            if !snap.state.is_active() {
                return snap;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for job {job_id}: {snap:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    use chrono::Utc;

    #[test]
    fn list_and_plan_never_fetch_and_return_expected_shapes() {
        let root = temp_dir("list-plan");
        let host = Arc::new(FakePackHost::new(vec![b'x'; 4096], None));
        let mgr = PackJobManager::new(
            Arc::clone(&host) as Arc<dyn PackHost + Send + Sync>,
            &root,
            root.join("models"),
        );

        let list = mgr.list(&hw_gpu_16gb()).unwrap();
        assert!(!list.checked_at.is_empty());
        assert!(list.packs.len() >= 5);
        assert_eq!(host.http_calls(), 0, "list must never fetch over HTTP");

        let coding = list
            .packs
            .iter()
            .find(|p| p.id == "coding-helper")
            .expect("coding-helper present");
        assert_eq!(coding.status, LocalPackStatus::NotSetUp);
        assert!(coding.download_bytes > 0);
        assert!(!coding.needs.is_empty());

        let plan = mgr.plan("coding-helper", &hw_gpu_16gb(), false).unwrap();
        assert!(plan.can_apply);
        assert!(plan.total_download_bytes > 0);
        assert!(matches!(plan.local_model, LocalPackModel::Selected { .. }));
        assert_eq!(host.http_calls(), 0, "plan must never fetch over HTTP");

        // Tiny machine gets NoFit for a pack needing a local model.
        let no_fit = mgr.plan("private-chat", &hw_tiny_4gb(), false).unwrap();
        assert!(!no_fit.can_apply);
        assert!(matches!(no_fit.local_model, LocalPackModel::NoFit { .. }));

        // Unknown pack returns NotFound.
        assert!(matches!(
            mgr.plan("nonexistent", &hw_gpu_16gb(), false),
            Err(LocalError::NotFound(_))
        ));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn job_lifecycle_stop_resume_conflict_and_shared_remove() {
        let root = temp_dir("lifecycle");
        let gate = Arc::new(AtomicBool::new(false));
        let host = Arc::new(FakePackHost::new(vec![b'm'; 32 * 1024], Some(Arc::clone(&gate))));
        *host.engine.http.chunk_delay.lock().unwrap() = Duration::from_millis(5);
        host.engine.http.chunk_size.store(4096, Ordering::SeqCst);

        let mgr = PackJobManager::new(
            Arc::clone(&host) as Arc<dyn PackHost + Send + Sync>,
            &root,
            root.join("models"),
        );

        // Start coding-helper; it installs engine then pauses at the model download gate.
        let started = mgr.start("coding-helper", &hw_gpu_16gb(), false).unwrap();
        assert!(started.state.is_active());
        assert_eq!(started.pack_id, "coding-helper");

        // Second start while running -> 409 Conflict.
        let conflict = mgr.start("private-chat", &hw_gpu_16gb(), false);
        assert!(matches!(conflict, Err(LocalError::Conflict(_))));

        // Wait until the engine step finishes and the job reaches the model step.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let snap = mgr.status(&started.job_id).unwrap();
            if snap.step_index >= 2 || !snap.state.is_active() {
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }

        // Stop cleanly while paused on the model download, then release the gate so the read unblocks and sees cancellation.
        let stopping = mgr.stop(&started.job_id).unwrap();
        assert!(stopping.cancel_requested);
        gate.store(true, Ordering::SeqCst);

        let stopped = wait_for_terminal(&mgr, &started.job_id);
        assert_eq!(stopped.state, PackJobState::Stopped);
        assert!(stopped.error.is_none());

        // Pack now shows as partly_set_up.
        let mid_list = mgr.list(&hw_gpu_16gb()).unwrap();
        let coding = mid_list
            .packs
            .iter()
            .find(|p| p.id == "coding-helper")
            .unwrap();
        assert!(matches!(coding.status, LocalPackStatus::PartlySetUp { .. }));

        // Starting again continues where it stopped and reaches Done.
        let resumed = mgr.start("coding-helper", &hw_gpu_16gb(), false).unwrap();
        let finished = wait_for_terminal(&mgr, &resumed.job_id);
        assert_eq!(finished.state, PackJobState::Done);
        assert_eq!(finished.overall_done_bytes, finished.overall_total_bytes);

        let after_list = mgr.list(&hw_gpu_16gb()).unwrap();
        let coding = after_list
            .packs
            .iter()
            .find(|p| p.id == "coding-helper")
            .unwrap();
        assert_eq!(coding.status, LocalPackStatus::Ready);

        // Install private-chat too (shares the same model and engine).
        let second = mgr.start("private-chat", &hw_gpu_16gb(), false).unwrap();
        let second_done = wait_for_terminal(&mgr, &second.job_id);
        assert_eq!(second_done.state, PackJobState::Done);

        // Removing coding-helper deletes its kits but keeps shared engine + model files.
        let removed = mgr.remove_pack("coding-helper").unwrap();
        assert!(removed.was_installed);
        assert!(!removed.removed_files.is_empty());
        assert!(!removed.kept_shared_files.is_empty());
        assert!(removed
            .kept_shared_files
            .iter()
            .any(|p| p.ends_with("test-model.gguf")));
        let shared_model = removed
            .kept_shared
            .iter()
            .find(|entry| entry.file.ends_with("test-model.gguf"))
            .expect("kept_shared should list owners for shared model");
        assert_eq!(
            shared_model.used_by,
            vec![LocalPackRef {
                id: "private-chat".to_string(),
                name: "Private chat on this computer".to_string(),
            }]
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn needs_passthrough_and_job_report_wire_shape_for_known_and_unknown_totals() {
        let coding = get_pack("coding-helper").unwrap();
        assert_eq!(plain_pack_needs(&coding), coding.needs);

        // Known total + seconds_left present + plain progress_text.
        let known_report = PackJobReport {
            checked_at: "2026-12-04T00:00:00Z".to_string(),
            job_id: "pack-job-1".to_string(),
            pack_id: "coding-helper".to_string(),
            pack_name: "Coding helper".to_string(),
            state: PackJobState::Running,
            cancel_requested: false,
            current_step: "Download local model".to_string(),
            step_index: 2,
            step_count: 4,
            phase: "downloading".to_string(),
            message: "Downloading model".to_string(),
            current_done_bytes: 1_288_490_189,
            current_total_bytes: 5_046_586_573,
            overall_done_bytes: 1_288_490_189,
            overall_total_bytes: 5_046_586_573,
            overall_total_known: true,
            progress_text: format_progress_text(
                PackJobState::Running,
                "model:demo",
                "downloading",
                "Downloading",
                1_288_490_189,
                true,
                5_046_586_573,
            ),
            seconds_left: Some(42),
            error: None,
        };
        assert_eq!(
            known_report.progress_text,
            "Downloading the model: 1.2 GB of 4.7 GB"
        );
        let known_json = serde_json::to_value(&known_report).unwrap();
        assert_eq!(known_json["overall_total_bytes"], 5_046_586_573u64);
        assert_eq!(known_json["seconds_left"], 42u64);
        assert_eq!(
            known_json["progress_text"],
            "Downloading the model: 1.2 GB of 4.7 GB"
        );
        let roundtrip_known: PackJobReport = serde_json::from_value(known_json).unwrap();
        assert_eq!(roundtrip_known, known_report);

        // Unknown total omits overall_total_bytes and seconds_left from JSON.
        let unknown_report = PackJobReport {
            overall_total_bytes: 0,
            overall_total_known: false,
            progress_text: format_progress_text(
                PackJobState::Running,
                "model:demo",
                "downloading",
                "Downloading",
                120 * 1024 * 1024,
                false,
                0,
            ),
            seconds_left: None,
            ..known_report
        };
        assert!(unknown_report.progress_text.contains("total size unknown"));
        let unknown_json = serde_json::to_value(&unknown_report).unwrap();
        assert!(unknown_json.get("overall_total_bytes").is_none());
        assert!(unknown_json.get("seconds_left").is_none());
        let roundtrip_unknown: PackJobReport = serde_json::from_value(unknown_json).unwrap();
        assert!(!roundtrip_unknown.overall_total_known);
        assert_eq!(roundtrip_unknown.overall_total_bytes, 0);
        assert_eq!(roundtrip_unknown.seconds_left, None);
    }

    #[test]
    fn context_methods_support_existing_local_model_and_paid_lane_readiness() {
        let root = temp_dir("context");
        let host = Arc::new(FakePackHost::new(vec![b'x'; 4096], None));
        let mgr = PackJobManager::new(
            Arc::clone(&host) as Arc<dyn PackHost + Send + Sync>,
            &root,
            root.join("models"),
        );

        let ctx_existing = PackSetupContext {
            existing_local_model: Some(ExistingLocalModel {
                label: "Local server on port 11434".to_string(),
                address: "http://127.0.0.1:11434".to_string(),
                model: "qwen2.5-coder".to_string(),
            }),
            force_own_model: false,
            has_paid_lane: Some(false),
        };

        let plan = mgr
            .plan_with_context("coding-helper", &hw_gpu_16gb(), false, &ctx_existing)
            .unwrap();
        assert!(plan.can_apply);
        assert_eq!(plan.total_download_bytes, 0);
        assert!(matches!(
            plan.local_model,
            LocalPackModel::ExistingServer { ref note, .. }
                if note == "Uses the model already answering on this computer: Local server on port 11434"
        ));

        let started = mgr
            .start_with_context("coding-helper", &hw_gpu_16gb(), false, &ctx_existing)
            .unwrap();
        let finished = wait_for_terminal(&mgr, &started.job_id);
        assert_eq!(finished.state, PackJobState::Done);
        assert_eq!(finished.progress_text, "Pack setup finished.");
        assert_eq!(host.http_calls(), 0);

        // Set up paid-chat and verify has_paid_lane gates Ready vs PartlySetUp.
        let paid_job = mgr
            .start_with_context("paid-chat", &hw_gpu_16gb(), false, &ctx_existing)
            .unwrap();
        let paid_done = wait_for_terminal(&mgr, &paid_job.job_id);
        assert_eq!(paid_done.state, PackJobState::Done);

        let list_no_paid = mgr.list_with_context(&hw_gpu_16gb(), &ctx_existing).unwrap();
        let paid_row = list_no_paid
            .packs
            .iter()
            .find(|p| p.id == "paid-chat")
            .unwrap();
        assert_eq!(
            paid_row.status,
            LocalPackStatus::PartlySetUp {
                missing: vec!["Add a paid model account in Settings".to_string()],
            }
        );

        let ctx_paid = PackSetupContext {
            has_paid_lane: Some(true),
            ..ctx_existing
        };
        let list_paid = mgr.list_with_context(&hw_gpu_16gb(), &ctx_paid).unwrap();
        let paid_row_ready = list_paid
            .packs
            .iter()
            .find(|p| p.id == "paid-chat")
            .unwrap();
        assert_eq!(paid_row_ready.status, LocalPackStatus::Ready);

        let _ = std::fs::remove_dir_all(&root);
    }
}

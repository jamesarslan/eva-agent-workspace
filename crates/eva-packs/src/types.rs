//! Public data types, plan structures, registry records, and errors for `eva-packs`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// File name of the pack ownership record inside the Eva data folder.
pub const PACKS_RECORD_FILE: &str = "packs.json";

/// Schema version written into [`PacksRegistry`].
pub const PACKS_SCHEMA_VERSION: u32 = 1;

/// Technical jargon words forbidden in user-facing built-in pack texts.
pub const JARGON_DENY_LIST: &[&str] = &["quantization", "VRAM", "GGUF", "inference"];

/// Kind of local model a pack asks for when it runs on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    SmallAndQuick,
    GoodAtCode,
    LargeContext,
}

impl ModelKind {
    /// Plain-language description of this model kind.
    pub const fn label(self) -> &'static str {
        match self {
            Self::SmallAndQuick => "small and quick",
            Self::GoodAtCode => "good at code",
            Self::LargeContext => "large context",
        }
    }
}

impl fmt::Display for ModelKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Declarative description of one Eva use-case pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pack {
    pub id: String,
    pub name: String,
    pub summary: String,
    /// Short plain phrases stating what this pack needs on the user's computer.
    #[serde(default)]
    pub needs: Vec<String>,
    #[serde(default)]
    pub model_kind: Option<ModelKind>,
    #[serde(default)]
    pub kits: Vec<String>,
    /// Plugin IDs suggested for this pack. Suggested only — never installed silently.
    #[serde(default)]
    pub suggested_plugins: Vec<String>,
    /// Optional services this pack can use, described by plain name only.
    #[serde(default)]
    pub optional_services: Vec<String>,
}

impl Pack {
    /// Returns `true` when this pack still makes sense without a local model
    /// (for example, using cloud models alongside its starter kits or optional services).
    pub fn allows_without_local_model(&self) -> bool {
        if self.model_kind.is_none() {
            return true;
        }
        if self.id == "private-chat" {
            return false;
        }
        !self.kits.is_empty()
            || !self.suggested_plugins.is_empty()
            || !self.optional_services.is_empty()
    }
}

/// A local model server that is already answering on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExistingLocalModel {
    pub label: String,
    pub address: String,
    pub model: String,
}

/// Options controlling how a pack is planned or listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackOptions {
    /// Eva data folder where `runtime/`, `kits/`, and `packs.json` live.
    pub data_dir: PathBuf,
    /// Folder where downloaded local model files are stored.
    pub models_dir: PathBuf,
    /// When `true`, skip setting up a local model and model runner even if the pack
    /// normally asks for one (for example, after accepting a fallback offer).
    pub without_local_model: bool,
    /// A local model server already answering on this computer, if the caller found one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing_local_model: Option<ExistingLocalModel>,
    /// When `true`, download the pack's own local model even when an existing server is answering.
    #[serde(default)]
    pub force_own_model: bool,
    /// Whether the caller has a paid model account configured (`None` preserves legacy default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_paid_lane: Option<bool>,
}

impl PackOptions {
    /// Create default options placing models under `data_dir/models`.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let models_dir = data_dir.join("models");
        Self {
            data_dir,
            models_dir,
            without_local_model: false,
            existing_local_model: None,
            force_own_model: false,
            has_paid_lane: None,
        }
    }

    /// Return a copy with a custom models directory.
    pub fn with_models_dir(mut self, models_dir: impl Into<PathBuf>) -> Self {
        self.models_dir = models_dir.into();
        self
    }

    /// Return a copy with `without_local_model` set.
    pub fn without_local_model(mut self, skip: bool) -> Self {
        self.without_local_model = skip;
        self
    }

    /// Return a copy informing `eva-packs` about a local model server already answering.
    pub fn with_existing_local_model(mut self, existing: ExistingLocalModel) -> Self {
        self.existing_local_model = Some(existing);
        self
    }

    /// Return a copy requesting the pack's own local model even when an existing server answers.
    pub fn with_force_own_model(mut self, force: bool) -> Self {
        self.force_own_model = force;
        self
    }

    /// Return a copy indicating whether a paid model lane is configured.
    pub fn with_paid_lane(mut self, has_paid: bool) -> Self {
        self.has_paid_lane = Some(has_paid);
        self
    }
}

/// What a single [`PackStep`] does when applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StepKind {
    /// Download and unpack the local model server build via `eva-engines`.
    Engine {
        backend: String,
        assets: Vec<String>,
    },
    /// Download and verify a local model from `eva-catalog`.
    Model {
        pick_id: String,
        model: String,
        label: String,
        repo: String,
        files: Vec<String>,
    },
    /// Use a local model server already answering on this computer (no download).
    UseExistingModel {
        label: String,
        address: String,
        model: String,
    },
    /// Copy bundled starter kit files from `eva-kits` into `data_dir/kits/<kit_id>`.
    Kit { kit_id: String, label: String },
    /// Record a zero-download pack as ready in `packs.json`.
    RecordOnly,
}

/// One ordered step in a [`PackPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackStep {
    pub id: String,
    pub description: String,
    pub download_bytes: u64,
    #[serde(default)]
    pub download_total_unknown: bool,
    pub disk_bytes: u64,
    pub done: bool,
    pub kind: StepKind,
}

impl fmt::Display for PackStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mark = if self.done { "done" } else { "todo" };
        write!(f, "[{mark}] {}: {}", self.id, self.description)
    }
}

/// Result of picking a local model for a pack against a machine's hardware.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LocalModelOutcome {
    /// This pack does not ask for a local model.
    NotNeeded,
    /// A fitting local model was chosen by `eva-recommend`.
    Selected {
        pick_id: String,
        label: String,
        fit_note: String,
    },
    /// No local model in the catalog fits this computer's memory.
    NoFit {
        reason: String,
        can_run_without_local_model: bool,
        offer: Option<String>,
    },
    /// A local model server is already answering on this computer and will be used directly.
    ExistingServer {
        label: String,
        address: String,
        model: String,
        note: String,
    },
    /// The caller chose to set up this pack without a local model.
    SkippedByChoice,
}

/// Plan produced by [`crate::plan_pack`] before anything is downloaded or written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackPlan {
    pub pack_id: String,
    pub pack_name: String,
    pub data_dir: PathBuf,
    pub models_dir: PathBuf,
    pub local_model: LocalModelOutcome,
    pub steps: Vec<PackStep>,
    pub total_download_bytes: u64,
    #[serde(default)]
    pub total_download_unknown: bool,
    pub total_disk_bytes: u64,
    pub free_disk_bytes: Option<u64>,
    /// Plain-language refusal reason if this plan cannot be applied as requested.
    pub refusal: Option<String>,
    /// Plugins suggested by this pack (never added automatically).
    pub suggested_plugins: Vec<String>,
    /// Optional services this pack can work with, by name only.
    pub optional_services: Vec<String>,
}

impl PackPlan {
    /// Returns `true` when the plan has no refusal and can be passed to [`crate::apply_pack`].
    pub fn can_apply(&self) -> bool {
        self.refusal.is_none()
    }
}

/// Total download bytes across a whole pack, distinguishing a known byte count from `"unknown"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TotalBytes {
    Known(u64),
    #[default]
    Unknown,
}

impl TotalBytes {
    /// Return the known total byte count, or `None` when unknown.
    pub const fn known(self) -> Option<u64> {
        match self {
            Self::Known(bytes) => Some(bytes),
            Self::Unknown => None,
        }
    }

    /// Return `true` when the total download size is not known ahead of time.
    pub const fn is_unknown(self) -> bool {
        matches!(self, Self::Unknown)
    }
}

impl Serialize for TotalBytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match *self {
            Self::Known(bytes) => serializer.serialize_u64(bytes),
            Self::Unknown => serializer.serialize_str("unknown"),
        }
    }
}

impl<'de> Deserialize<'de> for TotalBytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TotalBytesVisitor;

        impl Visitor<'_> for TotalBytesVisitor {
            type Value = TotalBytes;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a non-negative byte count or the string \"unknown\"")
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(TotalBytes::Known(value))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                u64::try_from(value)
                    .map(TotalBytes::Known)
                    .map_err(|_| E::custom("total bytes cannot be negative"))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                if value.eq_ignore_ascii_case("unknown") {
                    Ok(TotalBytes::Unknown)
                } else {
                    Err(E::custom(format!(
                        "expected \"unknown\" or byte count, got '{value}'"
                    )))
                }
            }
        }

        deserializer.deserialize_any(TotalBytesVisitor)
    }
}

/// Progress update emitted while [`crate::apply_pack`] runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackProgress {
    pub pack_id: String,
    pub step_id: String,
    pub step_index: usize,
    pub step_count: usize,
    pub phase: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    #[serde(default)]
    pub overall_done_bytes: u64,
    #[serde(default)]
    pub overall_total: TotalBytes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds_left: Option<u64>,
}

/// Outcome of one step during [`crate::apply_pack`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepOutcome {
    Applied,
    AlreadyDone,
    Cancelled,
    Failed,
}

/// Per-step result inside [`ApplyReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepReport {
    pub step_id: String,
    pub description: String,
    pub outcome: StepOutcome,
    pub detail: String,
}

/// Summary returned by [`crate::apply_pack`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyReport {
    pub pack_id: String,
    pub completed: bool,
    pub cancelled: bool,
    pub steps: Vec<StepReport>,
}

/// Persisted ownership record for a single pack in `data_dir/packs.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPackRecord {
    pub pack_id: String,
    pub complete: bool,
    #[serde(default)]
    pub without_local_model: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing_local_model: Option<ExistingLocalModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default)]
    pub kits: Vec<String>,
    /// Exact files brought by this pack so removal deletes only unshared files.
    #[serde(default)]
    pub files: Vec<PathBuf>,
}

/// Top-level JSON structure persisted in `data_dir/packs.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacksRegistry {
    pub schema: u32,
    #[serde(default)]
    pub packs: BTreeMap<String, InstalledPackRecord>,
}

impl Default for PacksRegistry {
    fn default() -> Self {
        Self {
            schema: PACKS_SCHEMA_VERSION,
            packs: BTreeMap::new(),
        }
    }
}

/// Identifier and display name of a pack that still references a shared file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackRef {
    pub id: String,
    pub name: String,
}

/// One shared file kept during pack removal, together with the packs that still use it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptSharedFile {
    pub file: PathBuf,
    pub used_by: Vec<PackRef>,
}

/// Summary returned by [`crate::remove_pack`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveReport {
    pub pack_id: String,
    pub was_installed: bool,
    pub removed_files: Vec<PathBuf>,
    pub kept_shared_files: Vec<PathBuf>,
    #[serde(default)]
    pub kept_shared: Vec<KeptSharedFile>,
}

/// Current installation state of a pack on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PackStatus {
    NotSetUp,
    PartlySetUp { missing: Vec<String> },
    Ready,
}

/// One row returned by [`crate::list_packs`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackState {
    pub pack: Pack,
    pub status: PackStatus,
    pub download_bytes: u64,
    pub disk_bytes: u64,
    pub local_model: LocalModelOutcome,
    pub refusal: Option<String>,
}

/// Plain-language errors returned by `eva-packs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackError {
    UnknownPack(String),
    Refused(String),
    Cancelled,
    Engine(String),
    Download(String),
    Kit(String),
    Catalog(String),
    PluginCatalog(String),
    Io(String),
    DamagedRecord(String),
}

impl fmt::Display for PackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownPack(id) => write!(f, "Unknown pack '{id}'."),
            Self::Refused(msg) => write!(f, "{msg}"),
            Self::Cancelled => write!(
                f,
                "Pack setup was stopped. Run it again to continue where it left off."
            ),
            Self::Engine(msg) => write!(f, "{msg}"),
            Self::Download(msg) => write!(f, "{msg}"),
            Self::Kit(msg) => write!(f, "{msg}"),
            Self::Catalog(msg) => write!(f, "{msg}"),
            Self::PluginCatalog(msg) => write!(f, "{msg}"),
            Self::Io(msg) => write!(f, "{msg}"),
            Self::DamagedRecord(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for PackError {}

/// Format a byte count into a plain human-readable size (for example, `1.4 GB` or `320 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    if bytes as f64 >= GB {
        format!("{:.1} GB", bytes as f64 / GB)
    } else if bytes as f64 >= MB {
        format!("{:.0} MB", (bytes as f64 / MB).ceil())
    } else if bytes as f64 >= KB {
        format!("{:.0} KB", (bytes as f64 / KB).ceil())
    } else {
        format!("{bytes} B")
    }
}

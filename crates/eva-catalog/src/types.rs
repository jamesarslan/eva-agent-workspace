//! Public serde types and error definitions for `eva-catalog`.

use std::fmt;

use eva_recommend::{
    Backend, EntrySettings, Evidence, KvPrecision, MemoryExtra, MemoryModel, Status,
};
use serde::{Deserialize, Serialize};

/// Error returned when loading, validating, or querying the model catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogError {
    /// The catalog file could not be read, parsed as JSON, or failed validation.
    Damaged { detail: String },
    /// The requested catalog pick id does not exist.
    NotFound { id: String },
    /// A repository name or file path would escape the library folder or is unsafe.
    UnsafePath { detail: String },
}

impl CatalogError {
    /// Returns the underlying validation or path-safety detail, if any.
    pub fn detail(&self) -> Option<&str> {
        match self {
            Self::Damaged { detail } | Self::UnsafePath { detail } => Some(detail),
            Self::NotFound { .. } => None,
        }
    }
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Damaged { detail } => {
                write!(f, "The model catalog is damaged: {detail}.")
            }
            Self::NotFound { .. } => {
                write!(
                    f,
                    "That model is no longer in the catalog. Reopen the model list and choose again."
                )
            }
            Self::UnsafePath { detail } => {
                write!(f, "Refused unsafe catalog path: {detail}.")
            }
        }
    }
}

impl std::error::Error for CatalogError {}

/// A discovered model on disk: its primary weight path, all shard files, and total byte size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryRow {
    pub path: String,
    pub files: Vec<String>,
    pub bytes: u64,
}

/// Top-level metadata from a parsed catalog file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogMeta {
    pub schema: u32,
    pub updated: String,
    pub engine_build: String,
}

/// Role of a file listed under a catalog model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileRole {
    Weights,
    Companion,
    Lora,
    Vision,
    Draft,
}

/// Tool-calling reliability rating of a catalog pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolCalling {
    Good,
    Ok,
    Weak,
    Unknown,
}

/// A single file required or offered by a catalog entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogFile {
    pub repo: String,
    pub revision: String,
    pub path: String,
    pub name: String,
    pub bytes: u64,
    pub sha256: Option<String>,
    pub role: FileRole,
}

/// Launch settings attached to a joined catalog entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogSettings {
    pub engine: String,
    pub kv: String,
    pub draft: bool,
    pub lora: bool,
    pub vision: bool,
    pub context: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_args: Option<Vec<String>>,
}

impl CatalogSettings {
    /// Convert to `eva_recommend::EntrySettings`.
    pub fn to_recommend_settings(&self) -> EntrySettings {
        EntrySettings {
            context: self.context,
            engine: Some(self.engine.clone()),
            kv: Some(self.kv.clone()),
            draft: Some(self.draft),
            lora: Some(self.lora),
            vision: Some(self.vision),
            thinking: self.thinking.clone(),
            engine_args: self.engine_args.clone(),
        }
    }
}

/// Memory sizing specification for a joined catalog entry.
///
/// Matches the Python catalog schema, where formula fields accept any finite non-negative number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "lowercase")]
pub enum CatalogMemoryModel {
    Formula {
        kv_kib_per_token: f64,
        kv_fixed_gib: f64,
        compute_gib: f64,
        compute_gib_metal: f64,
        token_overhead_bytes: f64,
    },
    Measured {
        need_gib: f64,
    },
    Tier,
}

impl CatalogMemoryModel {
    /// Convert to `eva_recommend::MemoryModel`.
    ///
    /// Note: `eva_recommend::MemoryModel::Formula` stores `kv_kib_per_token` and
    /// `token_overhead_bytes` as `u64`, so non-negative finite floats are rounded to `u64`.
    pub fn to_recommend_memory_model(&self) -> MemoryModel {
        match *self {
            Self::Formula {
                kv_kib_per_token,
                kv_fixed_gib,
                compute_gib,
                compute_gib_metal,
                token_overhead_bytes,
            } => MemoryModel::Formula {
                kv_kib_per_token: kv_kib_per_token.round().max(0.0) as u64,
                kv_fixed_gib,
                compute_gib,
                compute_gib_metal,
                token_overhead_bytes: token_overhead_bytes.round().max(0.0) as u64,
            },
            Self::Measured { need_gib } => MemoryModel::Measured { need_gib },
            Self::Tier => MemoryModel::Tier,
        }
    }
}

/// A validated, pre-joined catalog pick ready for display, disk checks, or recommendation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub id: String,
    pub model: String,
    pub label: String,
    pub repo: String,
    pub revision: String,
    pub engine: String,
    pub licence: String,
    pub licence_note: String,
    pub backends: Vec<Backend>,
    pub min_memory_gib: f64,
    pub rank: u32,
    pub status: Status,
    pub tool_calling: ToolCalling,
    pub why: String,
    pub settings: CatalogSettings,
    pub kv: KvPrecision,
    pub extras: Vec<MemoryExtra>,
    pub files: Vec<CatalogFile>,
    pub download_bytes: u64,
    pub resident_bytes: u64,
    pub lora_bytes: u64,
    pub memory_model: CatalogMemoryModel,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drafter: Vec<CatalogFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured_on: Option<String>,
}

impl CatalogEntry {
    /// Convert this catalog entry to `eva_recommend::CatalogEntry` for sizing and recommendation.
    ///
    /// Note: `eva_recommend::CatalogEntry` stores `min_memory_gib` as `u64` and omits download
    /// metadata (`repo`, `revision`, `licence`, `tool_calling`, `why`, `files`, `download_bytes`,
    /// `drafter`).
    pub fn to_recommend_entry(&self) -> eva_recommend::CatalogEntry {
        eva_recommend::CatalogEntry {
            id: self.id.clone(),
            model: self.model.clone(),
            label: self.label.clone(),
            engine: self.engine.clone(),
            licence_note: self.licence_note.clone(),
            backends: self.backends.clone(),
            min_memory_gib: self.min_memory_gib.round().max(0.0) as u64,
            rank: self.rank,
            status: self.status,
            measured_on: self.measured_on.clone(),
            evidence: self.evidence.clone(),
            settings: self.settings.to_recommend_settings(),
            kv: self.kv,
            extras: self.extras.clone(),
            resident_bytes: self.resident_bytes,
            lora_bytes: self.lora_bytes,
            memory_model: self.memory_model.to_recommend_memory_model(),
        }
    }
}

/// A parsed and validated model catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub meta: CatalogMeta,
    pub entries: Vec<CatalogEntry>,
}

/// On-disk installation status of a catalog entry in a library folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledStatus {
    pub installed: bool,
    pub model: String,
    pub have_bytes: u64,
    pub total_bytes: u64,
}

/// Policy deciding whether a pick's `engine_args` are accepted by the local engine.
pub enum EngineArgsPolicy<'a> {
    /// Reject every pick's `engine_args` (equivalent to Python `accepts=None`).
    RejectAll,
    /// Accept all syntactically valid `engine_args` (equivalent to Python `accepts=list`).
    AcceptAll,
    /// Custom validator returning `true` when the entire `engine_args` list is accepted.
    Custom(&'a dyn Fn(&[String]) -> bool),
}

impl EngineArgsPolicy<'_> {
    pub(crate) fn accepts(&self, args: &[String]) -> bool {
        match self {
            Self::RejectAll => false,
            Self::AcceptAll => true,
            Self::Custom(predicate) => predicate(args),
        }
    }
}

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

/// Number of bytes in one gibibyte (`2^30`).
pub const GIB: f64 = 1_073_741_824.0;

/// Minimum discrete GPU VRAM in GiB required to run catalog models on the GPU.
pub const MIN_GPU_GIB: f64 = 5.0;

/// Schema version emitted in [`HardwareInfo`].
pub const SCHEMA_VERSION: u32 = 1;

/// Round a floating-point value to 2 decimal places using round-half-to-even
/// (matching Python's `round(x, 2)`).
pub(crate) fn round2(value: f64) -> f64 {
    let rounded = (value * 100.0).round_ties_even() / 100.0;
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

/// Operating system family reported in [`HardwareInfo`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OsKind {
    Linux,
    Windows,
    Macos,
    Other,
}

impl OsKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Other => "other",
        }
    }
}

impl fmt::Display for OsKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// GPU vendor identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    None,
}

impl GpuVendor {
    /// Map a 4-character lowercase PCI vendor ID to a supported [`GpuVendor`].
    pub fn from_pci_vendor(hex4: &str) -> Option<Self> {
        match hex4 {
            "10de" => Some(Self::Nvidia),
            "1002" => Some(Self::Amd),
            "8086" => Some(Self::Intel),
            _ => Option::None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Nvidia => "nvidia",
            Self::Amd => "amd",
            Self::Intel => "intel",
            Self::Apple => "apple",
            Self::None => "none",
        }
    }

    /// Display name used in user-facing labels and notes.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Nvidia => "NVIDIA",
            Self::Amd => "AMD",
            Self::Intel => "Intel",
            Self::Apple => "Apple",
            Self::None => "None",
        }
    }
}

impl fmt::Display for GpuVendor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Provenance of a detected GPU record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GpuSource {
    #[serde(rename = "sysfs")]
    Sysfs,
    #[serde(rename = "nvidia-smi")]
    NvidiaSmi,
    #[serde(rename = "registry")]
    Registry,
    #[serde(rename = "metal")]
    Metal,
    #[serde(rename = "")]
    Unknown,
}

impl GpuSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sysfs => "sysfs",
            Self::NvidiaSmi => "nvidia-smi",
            Self::Registry => "registry",
            Self::Metal => "metal",
            Self::Unknown => "",
        }
    }
}

impl fmt::Display for GpuSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Execution backend selected for local models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Cuda,
    Vulkan,
    Metal,
    Cpu,
}

impl Backend {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cuda => "cuda",
            Self::Vulkan => "vulkan",
            Self::Metal => "metal",
            Self::Cpu => "cpu",
        }
    }
}

impl fmt::Display for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Memory pool kind used to size models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryKind {
    Vram,
    Unified,
    Ram,
}

impl MemoryKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Vram => "vram",
            Self::Unified => "unified",
            Self::Ram => "ram",
        }
    }
}

impl fmt::Display for MemoryKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How the Apple Metal working-set limit was obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkingSetSource {
    Metal,
    Estimate,
}

impl WorkingSetSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Metal => "metal",
            Self::Estimate => "estimate",
        }
    }
}

impl fmt::Display for WorkingSetSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A single detected GPU.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuInfo {
    pub vendor: GpuVendor,
    pub name: String,
    pub memory_gib: Option<f64>,
    pub free_gib: Option<f64>,
    pub source: GpuSource,
    pub pci_id: Option<String>,
    pub driver: Option<String>,
    /// Whether this GPU shares memory with system RAM (e.g. Apple Silicon unified memory).
    pub shared_memory: bool,
}

impl GpuInfo {
    /// Construct a [`GpuInfo`] with `shared_memory` derived from `vendor`/`source`.
    pub fn new(
        vendor: GpuVendor,
        name: impl Into<String>,
        memory_gib: Option<f64>,
        free_gib: Option<f64>,
        source: GpuSource,
        pci_id: Option<String>,
        driver: Option<String>,
    ) -> Self {
        let shared_memory = vendor == GpuVendor::Apple || source == GpuSource::Metal;
        Self {
            vendor,
            name: name.into(),
            memory_gib,
            free_gib,
            source,
            pci_id,
            driver,
            shared_memory,
        }
    }
}

/// Full hardware description of a machine.
///
/// Field names match the JSON schema consumed by `eva-recommend::Hardware`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HardwareInfo {
    pub schema: u32,
    pub os: OsKind,
    pub arch: String,
    pub cpu: String,
    pub cpu_cores: usize,
    pub ram_gib: f64,
    pub ram_free_gib: f64,
    pub unified: bool,
    pub gpus: Vec<GpuInfo>,
    pub primary: Option<usize>,
    pub gpu_vendor: GpuVendor,
    pub backend: Backend,
    pub memory_kind: MemoryKind,
    pub memory_gib: Option<f64>,
    pub free_gib: Option<f64>,
    pub working_set_gib: Option<f64>,
    pub working_set_source: Option<WorkingSetSource>,
    pub label: String,
    pub unknown: Vec<String>,
    pub notes: Vec<String>,
}

/// Legacy summary tuple view (`name`, `total_gib`, `free_gib`, `ram_gib`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HardwareSummary {
    pub name: String,
    pub total_gib: f64,
    pub free_gib: f64,
    pub ram_gib: f64,
}

/// Typed value from a Windows registry entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RegistryValue {
    String(String),
    Integer(u64),
    Bytes(Vec<u8>),
}

/// Key-value map representing one Windows display adapter registry subkey.
pub type RegistryRow = BTreeMap<String, RegistryValue>;

/// Verdict from [`crate::fit`] describing whether a model file size fits in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FitVerdict {
    #[serde(rename = "Unified memory candidate")]
    UnifiedMemoryCandidate,
    #[serde(rename = "Exceeds memory estimate")]
    ExceedsMemoryEstimate,
    #[serde(rename = "GPU unknown")]
    GpuUnknown,
    #[serde(rename = "GPU candidate")]
    GpuCandidate,
    #[serde(rename = "Offload candidate")]
    OffloadCandidate,
    #[serde(rename = "Exceeds estimate")]
    ExceedsEstimate,
}

impl FitVerdict {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnifiedMemoryCandidate => "Unified memory candidate",
            Self::ExceedsMemoryEstimate => "Exceeds memory estimate",
            Self::GpuUnknown => "GPU unknown",
            Self::GpuCandidate => "GPU candidate",
            Self::OffloadCandidate => "Offload candidate",
            Self::ExceedsEstimate => "Exceeds estimate",
        }
    }
}

impl fmt::Display for FitVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

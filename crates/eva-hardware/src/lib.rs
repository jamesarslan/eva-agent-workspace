//! Detect local CPU, RAM, and GPU hardware, summarise it, and classify model memory fit.
#![forbid(unsafe_code)]

pub mod nvidia;
pub mod pci;
pub mod probe;
pub mod registry;
pub mod summary;
pub mod types;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;

pub use nvidia::{
    nvidia_smi_candidates, nvidia_smi_gpus, query_nvidia_smi, NVIDIA_SMI_ARGS, NVIDIA_SMI_TIMEOUT,
    WSL_NVIDIA_SMI,
};
pub use pci::{linux_gpus, pci_name, DEFAULT_PCI_IDS};
pub use probe::{
    is_unified_memory, normalise_arch, parse_proc_cpuinfo, parse_sysctl_wired_limit_mb,
    run_command, CommandOutput, RealProbe, SystemProbe,
};
pub use registry::{
    parse_reg_query_cpu_name, parse_reg_query_display_class, registry_gpus, CPU_KEY,
    DISPLAY_CLASS, REGISTRY_VALUES,
};
pub use summary::{
    fit, hardware_legacy, merge_gpus, primary_gpu, summarise, working_set_estimate,
};
pub use types::{
    Backend, FitVerdict, GpuInfo, GpuSource, GpuVendor, HardwareInfo, HardwareSummary, MemoryKind,
    OsKind, RegistryRow, RegistryValue, WorkingSetSource, GIB, MIN_GPU_GIB, SCHEMA_VERSION,
};

use types::round2;

static HARDWARE_CACHE: Mutex<Option<HardwareInfo>> = Mutex::new(None);

/// Fallback [`HardwareInfo`] returned when hardware inspection fails unexpectedly.
pub fn blank_hardware_info() -> HardwareInfo {
    let mut blank = summarise(
        OsKind::Other,
        "",
        "",
        0,
        0.0,
        0.0,
        Vec::new(),
        false,
        None,
        None,
    );
    blank
        .unknown
        .push("Eva could not inspect this computer's hardware.".to_string());
    blank
}

/// Detect hardware using the supplied [`SystemProbe`].
pub fn detect_with(probe: &dyn SystemProbe) -> HardwareInfo {
    let os = probe.os();
    let arch = normalise_arch(&probe.arch());
    let (ram_total, ram_avail) = probe.ram_bytes().unwrap_or((0, 0));
    let ram_gib = round2(ram_total as f64 / GIB);
    let ram_free_gib = round2(ram_avail as f64 / GIB);
    let cpu = probe.cpu_name();
    let cpu_cores = probe.cpu_cores();

    if is_unified_memory(os, &arch) {
        let limit = probe.metal_working_set_bytes().filter(|&b| b > 0);
        let chip_name = if cpu.is_empty() {
            "Apple Silicon".to_string()
        } else {
            cpu.clone()
        };
        let chip = GpuInfo::new(
            GpuVendor::Apple,
            chip_name,
            Some(ram_gib),
            Some(ram_free_gib),
            GpuSource::Metal,
            None,
            None,
        );
        let (ws_gib, ws_source) = match limit {
            Some(bytes) => (Some(round2(bytes as f64 / GIB)), Some(WorkingSetSource::Metal)),
            None => (
                Some(working_set_estimate(ram_gib)),
                Some(WorkingSetSource::Estimate),
            ),
        };
        return summarise(
            os,
            arch,
            cpu,
            cpu_cores,
            ram_gib,
            ram_free_gib,
            vec![chip],
            true,
            ws_gib,
            ws_source,
        );
    }

    let found = match os {
        OsKind::Linux => probe.linux_gpus(),
        OsKind::Windows => registry_gpus(&probe.registry_rows()),
        _ => Vec::new(),
    };
    let smi = nvidia_smi_gpus(&query_nvidia_smi(probe));
    let gpus = merge_gpus(found, smi);
    summarise(
        os,
        arch,
        cpu,
        cpu_cores,
        ram_gib,
        ram_free_gib,
        gpus,
        false,
        None,
        None,
    )
}

/// Thread-safe cache for [`HardwareInfo`] that catches panics from a detector
/// and returns [`blank_hardware_info`] on failure.
#[derive(Debug, Default)]
pub struct HardwareCache {
    slot: Mutex<Option<HardwareInfo>>,
}

impl HardwareCache {
    pub const fn new() -> Self {
        Self {
            slot: Mutex::new(None),
        }
    }

    pub fn get_or_detect<F>(&self, refresh: bool, detect: F) -> HardwareInfo
    where
        F: FnOnce() -> HardwareInfo,
    {
        let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if refresh || guard.is_none() {
            let value = catch_unwind(AssertUnwindSafe(detect)).unwrap_or_else(|_| blank_hardware_info());
            *guard = Some(value);
        }
        guard.clone().unwrap_or_else(blank_hardware_info)
    }
}

/// Stable description of this computer; cached across calls unless `refresh` is
/// `true`. Never panics.
pub fn hardware_info(refresh: bool) -> HardwareInfo {
    let mut guard = HARDWARE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if refresh || guard.is_none() {
        let value =
            catch_unwind(AssertUnwindSafe(|| detect_with(&RealProbe))).unwrap_or_else(|_| blank_hardware_info());
        *guard = Some(value);
    }
    guard.clone().unwrap_or_else(blank_hardware_info)
}

/// Legacy view `(name, total_gib, free_gib, ram_gib)` of [`hardware_info`].
pub fn hardware() -> HardwareSummary {
    hardware_legacy(&hardware_info(true))
}

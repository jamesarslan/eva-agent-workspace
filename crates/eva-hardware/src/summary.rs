use std::cmp::Ordering;
use std::collections::HashSet;

use crate::types::{
    round2, Backend, FitVerdict, GpuInfo, GpuSource, GpuVendor, HardwareInfo, HardwareSummary,
    MemoryKind, OsKind, WorkingSetSource, GIB, MIN_GPU_GIB, SCHEMA_VERSION,
};

fn memory_unread_message(vendor: GpuVendor) -> Option<&'static str> {
    match vendor {
        GpuVendor::Nvidia => Some(
            "Eva could not read this NVIDIA GPU's memory because nvidia-smi did \
             not answer; install or repair the NVIDIA driver, then choose Check again.",
        ),
        GpuVendor::Amd => Some("Eva could not read this AMD GPU's memory from its driver."),
        GpuVendor::Intel => Some("Eva cannot read Intel GPU memory on this system."),
        GpuVendor::Apple | GpuVendor::None => None,
    }
}

/// Merge OS-detected GPUs (sysfs or Windows registry) with `nvidia-smi` results.
/// When `smi` is non-empty it replaces any NVIDIA entries from `detected`.
pub fn merge_gpus(detected: Vec<GpuInfo>, smi: Vec<GpuInfo>) -> Vec<GpuInfo> {
    if smi.is_empty() {
        return detected;
    }
    let mut merged = smi;
    merged.extend(detected.into_iter().filter(|g| g.vendor != GpuVendor::Nvidia));
    merged
}

fn vendor_priority(vendor: GpuVendor) -> i32 {
    match vendor {
        GpuVendor::Nvidia => 0,
        GpuVendor::Amd => 1,
        GpuVendor::Intel => 2,
        GpuVendor::Apple => 3,
        GpuVendor::None => 4,
    }
}

/// Pick the index of the primary GPU from `gpus`, or `None` if empty.
///
/// Prefers non-registry GPUs with known memory, then largest VRAM, then vendor
/// order (`nvidia`, `amd`, `intel`), then earliest index.
pub fn primary_gpu(gpus: &[GpuInfo]) -> Option<usize> {
    if gpus.is_empty() {
        return None;
    }
    let mut best_idx = 0usize;
    for idx in 1..gpus.len() {
        if compare_gpu(idx, &gpus[idx], best_idx, &gpus[best_idx]) == Ordering::Greater {
            best_idx = idx;
        }
    }
    Some(best_idx)
}

fn compare_gpu(a_idx: usize, a: &GpuInfo, b_idx: usize, b: &GpuInfo) -> Ordering {
    let a_live = a.memory_gib.is_some() && a.source != GpuSource::Registry;
    let b_live = b.memory_gib.is_some() && b.source != GpuSource::Registry;
    a_live
        .cmp(&b_live)
        .then_with(|| {
            let a_mem = a.memory_gib.unwrap_or(0.0);
            let b_mem = b.memory_gib.unwrap_or(0.0);
            a_mem.total_cmp(&b_mem)
        })
        .then_with(|| (-vendor_priority(a.vendor)).cmp(&(-vendor_priority(b.vendor))))
        .then_with(|| b_idx.cmp(&a_idx))
}

/// Estimate the Apple Metal working set in GiB from installed unified memory.
pub fn working_set_estimate(ram_gib: f64) -> f64 {
    let fraction = if ram_gib > 32.0 { 0.75 } else { 0.66 };
    round2(ram_gib * fraction)
}

/// Build a [`HardwareInfo`] summary from detected system facts.
#[allow(clippy::too_many_arguments)]
pub fn summarise(
    os: OsKind,
    arch: impl Into<String>,
    cpu: impl Into<String>,
    cpu_cores: usize,
    ram_gib: f64,
    ram_free_gib: f64,
    gpus: Vec<GpuInfo>,
    unified: bool,
    working_set_gib: Option<f64>,
    working_set_source: Option<WorkingSetSource>,
) -> HardwareInfo {
    let arch = arch.into();
    let cpu = cpu.into();
    let mut unknown = Vec::new();
    let mut notes = Vec::new();

    let index = if unified && !gpus.is_empty() {
        Some(0)
    } else {
        primary_gpu(&gpus)
    };

    let mut vendor = GpuVendor::None;
    let mut backend = Backend::Cpu;
    let mut memory_kind = MemoryKind::Ram;
    let mut memory_gib = Some(ram_gib);
    let mut free_gib = Some(ram_free_gib);
    let label: String;

    if unified {
        vendor = GpuVendor::Apple;
        backend = Backend::Metal;
        memory_kind = MemoryKind::Unified;
        let chip_name = if cpu.is_empty() { "Apple Silicon" } else { &cpu };
        label = format!("{chip_name} · {ram_gib:.0} GiB unified memory");
        if working_set_source == Some(WorkingSetSource::Estimate) {
            unknown.push(
                "Metal did not report its memory limit, so Eva estimated it \
                 from the installed memory."
                    .to_string(),
            );
        }
    } else if let Some(idx) = index {
        let gpu = &gpus[idx];
        vendor = gpu.vendor;
        let name = &gpu.name;
        let size = gpu.memory_gib;
        let gpu_backend = if vendor == GpuVendor::Nvidia {
            Backend::Cuda
        } else {
            Backend::Vulkan
        };
        match size {
            None => {
                backend = gpu_backend;
                memory_kind = MemoryKind::Vram;
                memory_gib = None;
                free_gib = None;
                label = format!("{name} · memory unknown");
                if let Some(msg) = memory_unread_message(vendor) {
                    unknown.push(msg.to_string());
                }
            }
            Some(s) if s < MIN_GPU_GIB => {
                label = format!("{name} · {s:.1} GiB (too small for local models)");
                notes.push(format!(
                    "{name} has {s:.1} GiB, which is too little for the catalog \
                     models, so models run on the processor."
                ));
            }
            Some(s) => {
                backend = gpu_backend;
                memory_kind = MemoryKind::Vram;
                memory_gib = Some(s);
                free_gib = gpu.free_gib;
                label = format!("{name} · {s:.1} GiB");
                if free_gib.is_none() {
                    unknown.push(
                        "Eva cannot read how much GPU memory is in use on this \
                         system."
                            .to_string(),
                    );
                }
                if gpu.source == GpuSource::Registry {
                    unknown.push(
                        "GPU details come from the Windows driver registry, which can \
                         still list a card that was removed."
                            .to_string(),
                    );
                }
                let same_count = gpus
                    .iter()
                    .filter(|g| g.vendor == vendor && g.memory_gib.unwrap_or(0.0) >= MIN_GPU_GIB)
                    .count();
                if same_count > 1 {
                    notes.push(format!(
                        "{same_count} {} GPUs were found; model picks are sized for \
                         the largest one.",
                        vendor.label()
                    ));
                }
            }
        }
    } else {
        label = format!("No supported GPU found · {ram_gib:.0} GiB memory");
    }

    HardwareInfo {
        schema: SCHEMA_VERSION,
        os,
        arch,
        cpu,
        cpu_cores,
        ram_gib,
        ram_free_gib,
        unified,
        gpus,
        primary: index,
        gpu_vendor: vendor,
        backend,
        memory_kind,
        memory_gib,
        free_gib,
        working_set_gib,
        working_set_source,
        label,
        unknown,
        notes,
    }
}

/// Produce the legacy `(name, total_gib, free_gib, ram_gib)` summary view from
/// a [`HardwareInfo`].
pub fn hardware_legacy(info: &HardwareInfo) -> HardwareSummary {
    let ram = info.ram_gib;
    if info.unified {
        let name = if info.cpu.is_empty() {
            "Apple Silicon".to_string()
        } else {
            info.cpu.clone()
        };
        return HardwareSummary {
            name,
            total_gib: ram,
            free_gib: info.ram_free_gib,
            ram_gib: ram,
        };
    }
    if info.memory_kind != MemoryKind::Vram || info.memory_gib.is_none() {
        return HardwareSummary {
            name: info.label.clone(),
            total_gib: 0.0,
            free_gib: 0.0,
            ram_gib: ram,
        };
    }
    let group: Vec<&GpuInfo> = info
        .gpus
        .iter()
        .filter(|g| g.vendor == info.gpu_vendor && g.memory_gib.unwrap_or(0.0) >= MIN_GPU_GIB)
        .collect();

    let names: Vec<&str> = group.iter().map(|g| g.name.as_str()).collect();
    let name = if names.len() == 1 {
        names[0].to_string()
    } else {
        let unique: HashSet<&str> = names.iter().copied().collect();
        if unique.len() == 1 && !names.is_empty() {
            format!("{}× {}", names.len(), names[0])
        } else {
            names.join(" + ")
        }
    };

    let total: f64 = group.iter().map(|g| g.memory_gib.unwrap_or(0.0)).sum();
    let free: f64 = group
        .iter()
        .map(|g| g.free_gib.unwrap_or_else(|| g.memory_gib.unwrap_or(0.0)))
        .sum();

    HardwareSummary {
        name,
        total_gib: round2(total),
        free_gib: round2(free),
        ram_gib: ram,
    }
}

/// Classify whether a model file of `size_bytes` fits in the given VRAM and RAM.
pub fn fit(size_bytes: u64, vram_gib: f64, ram_gib: f64, unified: bool) -> FitVerdict {
    let gib = size_bytes as f64 / GIB;
    if unified {
        return if gib <= ram_gib * 0.80 {
            FitVerdict::UnifiedMemoryCandidate
        } else {
            FitVerdict::ExceedsMemoryEstimate
        };
    }
    if vram_gib <= 0.0 {
        return FitVerdict::GpuUnknown;
    }
    if gib <= vram_gib * 0.80 {
        return FitVerdict::GpuCandidate;
    }
    if gib <= 0.80 * (ram_gib + vram_gib) {
        return FitVerdict::OffloadCandidate;
    }
    FitVerdict::ExceedsEstimate
}

impl HardwareInfo {
    /// Classify whether a model file of `size_bytes` fits on this machine.
    pub fn fit(&self, size_bytes: u64) -> FitVerdict {
        let vram = if self.memory_kind == MemoryKind::Vram {
            self.memory_gib.unwrap_or(0.0)
        } else {
            0.0
        };
        fit(size_bytes, vram, self.ram_gib, self.unified)
    }
}

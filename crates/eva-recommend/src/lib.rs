//! Pick a catalog model for a hardware description. Pure: no files, network or clock.
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

/// Number of bytes in one gibibyte (2^30).
pub const GIB: f64 = 1_073_741_824.0;

/// KV-cache memory multiplier for 16-bit floating-point cache (`f16`).
pub const KV_FACTOR_F16: f64 = 1.0;
/// KV-cache memory multiplier for 8-bit integer quantized cache (`q8_0`).
pub const KV_FACTOR_Q8_0: f64 = 0.5;
/// KV-cache memory multiplier for 8-bit floating-point cache (`fp8`).
pub const KV_FACTOR_FP8: f64 = 0.5;
/// KV-cache memory multiplier for 4-bit integer quantized cache (`q4_0`).
pub const KV_FACTOR_Q4_0: f64 = 0.28;

/// Tolerance in GiB when checking `min_memory_gib` for discrete GPU and unified-memory tiers
/// (for example, a nominal 32 GB card reporting 31.84 GiB).
pub const TIER_SLACK: f64 = 0.5;
/// Tolerance in GiB when checking `min_memory_gib` for system RAM tiers, allowing for
/// BIOS/hardware-reserved memory on nominal 32 GB machines.
pub const RAM_TIER_SLACK: f64 = 2.0;
/// Maximum fraction of total memory that the smallest model's resident weights may occupy
/// for it to be offered as a `try` fallback when nothing else fits.
pub const TRY_FRACTION: f64 = 0.5;

/// Estimated Metal working-set fraction of unified memory on Macs with at most 32 GiB RAM.
pub const METAL_WORKING_SET_FRACTION_SMALL: f64 = 0.66;
/// Estimated Metal working-set fraction of unified memory on Macs with more than 32 GiB RAM.
pub const METAL_WORKING_SET_FRACTION_LARGE: f64 = 0.75;
/// Unified-memory threshold in GiB separating the small and large Metal working-set fractions.
pub const METAL_WORKING_SET_THRESHOLD_GIB: f64 = 32.0;
/// Headroom in GiB subtracted from the Metal working set to obtain usable memory.
pub const METAL_HEADROOM_GIB: f64 = 1.0;

/// Minimum system RAM reserve in GiB kept for the OS and applications on CPU sizing.
pub const RAM_MIN_RESERVE_GIB: f64 = 4.0;
/// Fraction of system RAM reserved for the OS and applications on CPU sizing when larger
/// than [`RAM_MIN_RESERVE_GIB`].
pub const RAM_RESERVE_FRACTION: f64 = 0.25;

/// Minimum discrete GPU VRAM reserve in GiB kept for driver/display overhead.
pub const VRAM_MIN_RESERVE_GIB: f64 = 1.5;
/// Fraction of discrete GPU VRAM reserved when larger than [`VRAM_MIN_RESERVE_GIB`].
pub const VRAM_RESERVE_FRACTION: f64 = 0.08;

/// Extra free-VRAM margin in GiB required before omitting the low-free-VRAM warning.
pub const FREE_VRAM_MARGIN_GIB: f64 = 1.0;

/// Execution backend for running a local model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Cuda,
    Vulkan,
    Metal,
    Cpu,
}

/// Memory pool kind used to size a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryKind {
    Vram,
    Unified,
    Ram,
}

impl MemoryKind {
    fn what(self) -> &'static str {
        match self {
            Self::Vram => "GPU memory",
            Self::Unified => "unified memory",
            Self::Ram => "system memory",
        }
    }

    fn place(self) -> &'static str {
        match self {
            Self::Vram => "GPU",
            Self::Unified => "Mac",
            Self::Ram => "computer",
        }
    }
}

/// KV-cache precision used by an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KvPrecision {
    #[default]
    F16,
    #[serde(rename = "q8_0")]
    Q8_0,
    Fp8,
    #[serde(rename = "q4_0")]
    Q4_0,
}

impl KvPrecision {
    /// Multiplier applied to f16 KV-cache size for this precision.
    pub fn factor(self) -> f64 {
        match self {
            Self::F16 => KV_FACTOR_F16,
            Self::Q8_0 => KV_FACTOR_Q8_0,
            Self::Fp8 => KV_FACTOR_FP8,
            Self::Q4_0 => KV_FACTOR_Q4_0,
        }
    }
}

/// Verification status of a catalog pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Measured,
    Suggested,
}

/// Fit classification of a catalog pick against a hardware description.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    Comfortable,
    Tight,
    Listed,
    No,
    Try,
    Unknown,
}

/// Method used to determine an entry's memory need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SizingMethod {
    Formula,
    Measured,
    Tier,
}

/// Hardware description consumed by the recommender.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hardware {
    pub backend: Backend,
    pub ram_gib: f64,
    #[serde(default)]
    pub memory_gib: Option<f64>,
    #[serde(default)]
    pub free_gib: Option<f64>,
    #[serde(default)]
    pub working_set_gib: Option<f64>,
    #[serde(default)]
    pub gpu_vendor: Option<String>,
    #[serde(default)]
    pub unknown: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Launch settings attached to a catalog entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntrySettings {
    pub context: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kv: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lora: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_args: Option<Vec<String>>,
}

/// Additional fixed memory cost (for example, an MTP draft head).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryExtra {
    pub label: String,
    pub gib: f64,
}

/// Trial run metadata attached to suggested unified-memory entries.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TrialEvidence {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_memory_gib: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// Evidence field on a catalog entry: either a result-file path or a trial object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Evidence {
    Path(String),
    Trial(TrialEvidence),
}

/// Memory sizing specification for a catalog entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "lowercase")]
pub enum MemoryModel {
    Formula {
        kv_kib_per_token: u64,
        kv_fixed_gib: f64,
        compute_gib: f64,
        compute_gib_metal: f64,
        token_overhead_bytes: u64,
    },
    Measured {
        need_gib: f64,
    },
    Tier,
}

/// Pre-joined catalog entry consumed by the recommender.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub id: String,
    pub model: String,
    pub label: String,
    pub engine: String,
    #[serde(default)]
    pub licence_note: String,
    pub backends: Vec<Backend>,
    pub min_memory_gib: u64,
    pub rank: u32,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured_on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
    pub settings: EntrySettings,
    #[serde(default)]
    pub kv: KvPrecision,
    #[serde(default)]
    pub extras: Vec<MemoryExtra>,
    pub resident_bytes: u64,
    #[serde(default)]
    pub lora_bytes: u64,
    pub memory_model: MemoryModel,
}

/// Usable memory budget computed from a hardware description.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Budget {
    pub kind: MemoryKind,
    pub total_gib: f64,
    pub usable_gib: f64,
    pub rule: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overhead_gib: Option<f64>,
}

/// Memory breakdown computed for a catalog entry on a backend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryNeed {
    pub method: SizingMethod,
    pub weights_gib: f64,
    pub context_gib: Option<f64>,
    pub compute_gib: Option<f64>,
    pub extras_gib: Option<f64>,
    pub need_gib: Option<f64>,
}

/// Full sizing evaluation of a catalog entry against a hardware budget.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sizing {
    pub method: SizingMethod,
    pub weights_gib: f64,
    pub context_gib: Option<f64>,
    pub compute_gib: Option<f64>,
    pub extras_gib: Option<f64>,
    pub need_gib: Option<f64>,
    pub fit: Fit,
    pub tier_ok: bool,
    pub kind: MemoryKind,
    pub total_gib: f64,
    pub usable_gib: f64,
    pub arithmetic: String,
}

/// Catalog entry paired with its computed sizing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RatedEntry {
    #[serde(flatten)]
    pub entry: CatalogEntry,
    pub sizing: Sizing,
}

/// Recommender output for a hardware description and catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recommendation {
    pub pick: Option<RatedEntry>,
    pub alternatives: Vec<RatedEntry>,
    pub backend: Backend,
    pub sizing_backend: Backend,
    pub budget: Budget,
    pub reason: String,
    pub warnings: Vec<String>,
}

fn round2(value: f64) -> f64 {
    // Format with exact binary-to-decimal round-half-to-even so we avoid double-rounding
    // from `value * 100.0` (matching CPython's `round(x, 2)`).
    let rounded: f64 = format!("{value:.2}").parse().unwrap_or(value);
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

/// Estimate the Metal working set in GiB from installed unified memory.
pub fn working_set_estimate(ram_gib: f64) -> f64 {
    let fraction = if ram_gib <= METAL_WORKING_SET_THRESHOLD_GIB {
        METAL_WORKING_SET_FRACTION_SMALL
    } else {
        METAL_WORKING_SET_FRACTION_LARGE
    };
    round2(fraction * ram_gib)
}

/// Backend used for memory sizing (falls back to CPU when discrete GPU memory is unknown).
pub fn sizing_backend(hardware: &Hardware) -> Backend {
    if matches!(hardware.backend, Backend::Cuda | Backend::Vulkan) && hardware.memory_gib.is_none()
    {
        return Backend::Cpu;
    }
    hardware.backend
}

/// Compute the usable memory budget for a hardware description.
pub fn budget(hardware: &Hardware) -> Budget {
    let backend = sizing_backend(hardware);
    let ram = hardware.ram_gib;
    if backend == Backend::Metal {
        let limit = match hardware.working_set_gib {
            Some(ws) if ws != 0.0 => ws,
            _ => working_set_estimate(ram),
        };
        let os_reserve = if ram > 16.0 {
            8.0
        } else if ram > 8.0 {
            6.0
        } else {
            3.5
        };
        return Budget {
            kind: MemoryKind::Unified,
            total_gib: ram,
            usable_gib: round2(limit - METAL_HEADROOM_GIB),
            rule: "Metal working set minus 1.0 GiB".to_string(),
            overhead_gib: Some(3.0 + os_reserve + 3.0),
        };
    }
    if backend == Backend::Cpu {
        let reserve = RAM_MIN_RESERVE_GIB.max(RAM_RESERVE_FRACTION * ram);
        return Budget {
            kind: MemoryKind::Ram,
            total_gib: ram,
            usable_gib: round2((ram - reserve).max(0.0)),
            rule: "system memory minus the larger of 4.0 GiB and 25%".to_string(),
            overhead_gib: None,
        };
    }
    let total = hardware.memory_gib.unwrap_or(0.0);
    let reserve = VRAM_MIN_RESERVE_GIB.max(VRAM_RESERVE_FRACTION * total);
    Budget {
        kind: MemoryKind::Vram,
        total_gib: total,
        usable_gib: round2(total - reserve),
        rule: "GPU memory minus the larger of 1.5 GiB and 8%".to_string(),
        overhead_gib: None,
    }
}

/// Estimate the memory needed by a catalog entry on the given backend.
pub fn need(entry: &CatalogEntry, backend: Backend) -> MemoryNeed {
    let weights_gib = round2(entry.resident_bytes as f64 / GIB);
    match entry.memory_model {
        MemoryModel::Measured { need_gib } => MemoryNeed {
            method: SizingMethod::Measured,
            weights_gib,
            context_gib: None,
            compute_gib: None,
            extras_gib: None,
            need_gib: Some(need_gib),
        },
        MemoryModel::Tier => MemoryNeed {
            method: SizingMethod::Tier,
            weights_gib,
            context_gib: None,
            compute_gib: None,
            extras_gib: None,
            need_gib: None,
        },
        MemoryModel::Formula {
            kv_kib_per_token,
            kv_fixed_gib,
            compute_gib,
            compute_gib_metal,
            token_overhead_bytes,
        } => {
            let ctx = entry.settings.context as f64;
            let context =
                ctx * (kv_kib_per_token as f64) * 1024.0 * entry.kv.factor() / GIB + kv_fixed_gib;
            let base_compute = if backend == Backend::Metal {
                compute_gib_metal
            } else {
                compute_gib
            };
            let compute = base_compute + ctx * (token_overhead_bytes as f64) / GIB;
            let extras: f64 = entry.extras.iter().map(|x| x.gib).sum::<f64>()
                + (entry.lora_bytes as f64) / GIB;
            MemoryNeed {
                method: SizingMethod::Formula,
                weights_gib,
                context_gib: Some(round2(context)),
                compute_gib: Some(round2(compute)),
                extras_gib: Some(round2(extras)),
                need_gib: Some(round2(weights_gib + context + compute + extras)),
            }
        }
    }
}

/// Rate a catalog entry against a hardware description.
pub fn rate(entry: &CatalogEntry, hardware: &Hardware) -> RatedEntry {
    let room = budget(hardware);
    let mem = need(entry, sizing_backend(hardware));
    let total = mem.need_gib;
    let slack = if room.kind == MemoryKind::Ram {
        RAM_TIER_SLACK
    } else {
        TIER_SLACK
    };
    let tier_ok = room.total_gib + slack >= entry.min_memory_gib as f64;
    let fit = if !tier_ok {
        Fit::No
    } else if let Some(need_gib) = total {
        if need_gib > room.usable_gib {
            Fit::No
        } else if room.kind == MemoryKind::Unified
            && need_gib + room.overhead_gib.unwrap_or(0.0) > room.total_gib
        {
            Fit::Tight
        } else {
            Fit::Comfortable
        }
    } else {
        Fit::Listed
    };

    let text = match (mem.method, total) {
        (SizingMethod::Formula, Some(need_gib)) => format!(
            "{:.2} weights + {:.2} context + {:.2} compute + {:.2} extras = {:.2} GiB",
            mem.weights_gib,
            mem.context_gib.unwrap_or(0.0),
            mem.compute_gib.unwrap_or(0.0),
            mem.extras_gib.unwrap_or(0.0),
            need_gib,
        ),
        (_, Some(need_gib)) => format!("{need_gib:.2} GiB measured peak"),
        (_, None) => format!(
            "listed for {} GB; memory use was not recorded",
            entry.min_memory_gib
        ),
    };

    let arithmetic = format!(
        "{text}; usable {:.2} of {:.2} GiB ({})",
        room.usable_gib, room.total_gib, room.rule
    );

    RatedEntry {
        entry: entry.clone(),
        sizing: Sizing {
            method: mem.method,
            weights_gib: mem.weights_gib,
            context_gib: mem.context_gib,
            compute_gib: mem.compute_gib,
            extras_gib: mem.extras_gib,
            need_gib: mem.need_gib,
            fit,
            tier_ok,
            kind: room.kind,
            total_gib: room.total_gib,
            usable_gib: room.usable_gib,
            arithmetic,
        },
    }
}

fn proof(pick: &RatedEntry, room: &Budget) -> String {
    if pick.entry.status == Status::Measured {
        let measured_on = pick.entry.measured_on.as_deref().unwrap_or("");
        return format!("This exact file was measured on {measured_on}.");
    }
    if room.kind == MemoryKind::Unified {
        if let Some(Evidence::Trial(trial)) = &pick.entry.evidence {
            if let Some(machine) = trial.machine.as_deref().filter(|m| !m.is_empty()) {
                let called = trial.tool_call.as_deref() == Some("passed");
                let did = if called {
                    "loaded, answered and called a tool"
                } else {
                    "loaded and answered"
                };
                return format!("A suggestion tested on {machine}, where it {did}.");
            }
        }
    }
    "A suggestion that has not been run on this hardware.".to_string()
}

fn window(pick: &RatedEntry) -> String {
    format!("{}K context", pick.entry.settings.context / 1024)
}

fn amount(pick: &RatedEntry, room: &Budget) -> String {
    let need_gib = pick.sizing.need_gib.unwrap_or(0.0);
    let at = window(pick);
    if room.kind != MemoryKind::Unified {
        return format!("it needs about {need_gib:.1} GiB at {at}");
    }
    if pick.sizing.method == SizingMethod::Measured {
        return format!("its recorded peak is {need_gib:.1} GiB at {at}");
    }
    format!("it needs an estimated {need_gib:.1} GiB at {at}")
}

fn share(sizing: &Sizing, room: &Budget, only: &str) -> String {
    format!(
        "a model can use {only}{:.1} of the {:.1} GiB of {} here",
        sizing.usable_gib,
        sizing.total_gib,
        room.kind.what()
    )
}

/// Produce the human-readable reason sentence for a chosen pick (or absence of one).
pub fn reason(pick: Option<&RatedEntry>, room: &Budget) -> String {
    let what = room.kind.what();
    let Some(pick) = pick else {
        return format!(
            "No catalog model fits {:.0} GiB of {what}, so use a hosted API or a \
             machine over SSH, or choose a file yourself in Advanced → Model library.",
            room.total_gib
        );
    };
    let sizing = &pick.sizing;
    let basis = proof(pick, room);
    let place = room.kind.place();
    let known = sizing.need_gib.is_some();
    let short = sizing
        .need_gib
        .is_some_and(|need_gib| need_gib > sizing.usable_gib);

    if sizing.fit == Fit::Try || short {
        if !short {
            return format!(
                "Even the smallest model in the catalog is listed for {} GB of {what} \
                 and this {place} has {:.1} GiB, so close other apps before you start \
                 it. {basis}",
                pick.entry.min_memory_gib, sizing.total_gib
            );
        }
        return format!(
            "Even the smallest model in the catalog is more than this {place} can \
             comfortably hold, so close other apps before you start it: {}, and {}. {basis}",
            amount(pick, room),
            share(sizing, room, "only ")
        );
    }

    if !known {
        return format!(
            "Listed for {} GB of {what} at {}, and this {place} has {:.1} GiB. {basis}",
            pick.entry.min_memory_gib,
            window(pick),
            sizing.total_gib
        );
    }

    let spare = if room.kind == MemoryKind::Unified {
        " with room to spare"
    } else {
        ""
    };
    let lead = match sizing.fit {
        Fit::Tight => format!("A tight fit on this {place}"),
        Fit::Unknown => {
            "Sized on system memory because the GPU memory could not be read".to_string()
        }
        _ => format!("Fits this {place}{spare}"),
    };
    format!(
        "{lead}: {}, and {}. {basis}",
        amount(pick, room),
        share(sizing, room, "")
    )
}

/// Pick the best fitting catalog model and up to two alternatives for a hardware description.
pub fn recommend(
    hardware: &Hardware,
    entries: &[CatalogEntry],
    engines: Option<&[&str]>,
) -> Recommendation {
    let backend = sizing_backend(hardware);
    let room = budget(hardware);

    let mut usable: Vec<&CatalogEntry> = entries
        .iter()
        .filter(|e| {
            e.backends.contains(&backend)
                && engines.is_none_or(|allowed| allowed.contains(&e.engine.as_str()))
        })
        .collect();

    usable.sort_by(|a, b| {
        b.min_memory_gib
            .cmp(&a.min_memory_gib)
            .then_with(|| a.rank.cmp(&b.rank))
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut ranked: Vec<RatedEntry> = Vec::new();
    for entry in &usable {
        let rated = rate(entry, hardware);
        let fits = rated.sizing.fit != Fit::No;
        if fits && ranked.iter().all(|r| r.entry.model != rated.entry.model) {
            ranked.push(rated);
        }
    }

    if ranked.is_empty() && !usable.is_empty() {
        if let Some(smallest) = usable
            .iter()
            .copied()
            .min_by(|a, b| a.resident_bytes.cmp(&b.resident_bytes).then_with(|| a.id.cmp(&b.id)))
        {
            if (smallest.resident_bytes as f64) / GIB <= TRY_FRACTION * room.total_gib {
                let mut rated = rate(smallest, hardware);
                rated.sizing.fit = Fit::Try;
                ranked.push(rated);
            }
        }
    }

    if backend != hardware.backend {
        for rated in &mut ranked {
            rated.sizing.fit = Fit::Unknown;
        }
    }

    let pick = ranked.first().cloned();
    let alternatives = if ranked.len() > 1 {
        ranked[1..ranked.len().min(3)].to_vec()
    } else {
        Vec::new()
    };

    let mut warnings = Vec::with_capacity(hardware.unknown.len() + hardware.notes.len() + 3);
    warnings.extend(hardware.unknown.iter().cloned());
    warnings.extend(hardware.notes.iter().cloned());

    if let Some(chosen) = &pick {
        let total = chosen.sizing.need_gib;
        let free = hardware.free_gib;
        if let (Some(need_gib), Some(free_gib)) = (total, free) {
            if room.kind == MemoryKind::Vram && need_gib > free_gib - FREE_VRAM_MARGIN_GIB {
                warnings.push(format!(
                    "Only {free_gib:.1} GiB of GPU memory is free right now; close other \
                     GPU apps before you start this model."
                ));
            }
        }
        if room.kind == MemoryKind::Vram && hardware.gpu_vendor.as_deref() == Some("intel") {
            warnings.push("No Intel GPU has been tested with Agent Workbench.".to_string());
        }
        if !chosen.entry.licence_note.is_empty() {
            warnings.push(chosen.entry.licence_note.clone());
        }
    }

    let reason_text = reason(pick.as_ref(), &room);
    Recommendation {
        pick,
        alternatives,
        backend: hardware.backend,
        sizing_backend: backend,
        budget: room,
        reason: reason_text,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;
    const RTX: &str = "an RTX 5090 (32 GB) on Windows";
    const SUGGESTED: &str = "A suggestion that has not been run on this hardware.";
    const MACHINE: &str = "an M3 Max 48 GB";

    #[derive(Clone, Copy)]
    struct FamilySpec {
        kv_kib_per_token: u64,
        kv_fixed_gib: f64,
        compute_gib: f64,
        compute_gib_metal: f64,
        token_overhead_bytes: u64,
    }

    const QWEN35: FamilySpec = FamilySpec {
        kv_kib_per_token: 32,
        kv_fixed_gib: 0.0,
        compute_gib: 0.6,
        compute_gib_metal: 2.0,
        token_overhead_bytes: 0,
    };
    const QWEN38: FamilySpec = FamilySpec {
        kv_kib_per_token: 64,
        kv_fixed_gib: 0.0,
        compute_gib: 1.0,
        compute_gib_metal: 2.0,
        token_overhead_bytes: 0,
    };
    const INKLING: FamilySpec = FamilySpec {
        kv_kib_per_token: 32,
        kv_fixed_gib: 0.16,
        compute_gib: 1.0,
        compute_gib_metal: 2.0,
        token_overhead_bytes: 24576,
    };
    const FLASH: FamilySpec = FamilySpec {
        kv_kib_per_token: 24,
        kv_fixed_gib: 0.0,
        compute_gib: 1.0,
        compute_gib_metal: 2.0,
        token_overhead_bytes: 0,
    };

    const IQ3_SIZE: u64 = 10_934_860_704;
    const Q4_SIZE: u64 = 17_659_407_264;
    const Q6_SIZE: u64 = 25_299_061_664;
    const SMALLEST_SIZE: u64 = 2_740_937_888;

    fn tried_text() -> String {
        format!("A suggestion tested on {MACHINE}, where it loaded, answered and called a tool.")
    }

    fn trial_evidence() -> Evidence {
        Evidence::Trial(TrialEvidence {
            machine: Some(MACHINE.to_string()),
            peak_memory_gib: Some(24.1),
            context: Some(32768),
            tool_call: Some("passed".to_string()),
            file: None,
        })
    }

    fn has_power_word(text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        ["battery", "mains", "power", "speed", "slow", "fast", "token"]
            .iter()
            .any(|word| lower.contains(word))
    }

    fn make_entry(
        id: &str,
        model: &str,
        backends: &[Backend],
        tier: u64,
        rank: u32,
        size: u64,
        context: u64,
        kv: KvPrecision,
        family: FamilySpec,
    ) -> CatalogEntry {
        CatalogEntry {
            id: id.to_string(),
            model: model.to_string(),
            label: model.to_string(),
            engine: "llama.cpp".to_string(),
            licence_note: String::new(),
            backends: backends.to_vec(),
            min_memory_gib: tier,
            rank,
            status: Status::Suggested,
            measured_on: None,
            evidence: None,
            settings: EntrySettings {
                context,
                engine: Some("llama.cpp".to_string()),
                kv: Some("auto".to_string()),
                draft: Some(false),
                lora: Some(false),
                vision: Some(false),
                thinking: None,
                engine_args: None,
            },
            kv,
            extras: Vec::new(),
            resident_bytes: size,
            lora_bytes: 0,
            memory_model: MemoryModel::Formula {
                kv_kib_per_token: family.kv_kib_per_token,
                kv_fixed_gib: family.kv_fixed_gib,
                compute_gib: family.compute_gib,
                compute_gib_metal: family.compute_gib_metal,
                token_overhead_bytes: family.token_overhead_bytes,
            },
        }
    }

    fn small(id: &str, model: &str, tier: u64, rank: u32, backends: &[Backend]) -> CatalogEntry {
        make_entry(
            id,
            model,
            backends,
            tier,
            rank,
            100 * MB,
            4096,
            KvPrecision::F16,
            QWEN38,
        )
    }

    fn gpu(memory: f64, backend: Backend) -> Hardware {
        Hardware {
            backend,
            ram_gib: 64.0,
            memory_gib: Some(memory),
            free_gib: None,
            working_set_gib: None,
            gpu_vendor: None,
            unknown: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn mac(ram: f64, working_set: Option<f64>) -> Hardware {
        Hardware {
            backend: Backend::Metal,
            ram_gib: ram,
            memory_gib: Some(ram),
            free_gib: None,
            working_set_gib: working_set,
            gpu_vendor: None,
            unknown: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn processor(ram: f64) -> Hardware {
        Hardware {
            backend: Backend::Cpu,
            ram_gib: ram,
            memory_gib: Some(ram),
            free_gib: None,
            working_set_gib: None,
            gpu_vendor: None,
            unknown: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn ids(result: &Recommendation) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(pick) = &result.pick {
            out.push(pick.entry.id.clone());
        }
        for alt in &result.alternatives {
            out.push(alt.entry.id.clone());
        }
        out
    }

    // --- NeedAndBudgetTest ---

    #[test]
    fn test_need_matches_research_examples() {
        let mtp = vec![MemoryExtra {
            label: "MTP draft head".to_string(),
            gib: 2.9,
        }];
        let shard = 54_817_524_224;
        let nine = make_entry(
            "a",
            "9b",
            &[Backend::Cuda],
            8,
            1,
            5_680_522_464,
            16384,
            KvPrecision::F16,
            QWEN35,
        );
        let mut drafted = make_entry(
            "c",
            "q4",
            &[Backend::Cuda],
            24,
            1,
            Q4_SIZE,
            32768,
            KvPrecision::Q8_0,
            QWEN38,
        );
        drafted.extras = mtp;
        let mainline = make_entry(
            "d",
            "ink",
            &[Backend::Cuda],
            24,
            2,
            17_629_760_736,
            32768,
            KvPrecision::F16,
            INKLING,
        );
        let eight = make_entry(
            "e",
            "q8",
            &[Backend::Cuda],
            48,
            2,
            29_047_086_048,
            131072,
            KvPrecision::Q8_0,
            QWEN38,
        );
        let widest = make_entry(
            "h",
            "fn",
            &[Backend::Metal],
            96,
            1,
            shard,
            131072,
            KvPrecision::F16,
            FLASH,
        );
        let rows = [
            (nine, Backend::Cuda, 6.39),
            (
                make_entry(
                    "b",
                    "iq3",
                    &[Backend::Cuda],
                    16,
                    1,
                    IQ3_SIZE,
                    32768,
                    KvPrecision::Q8_0,
                    QWEN38,
                ),
                Backend::Vulkan,
                12.18,
            ),
            (drafted.clone(), Backend::Cuda, 21.35),
            (mainline, Backend::Cuda, 19.33),
            (eight, Backend::Cuda, 32.05),
            (
                make_entry(
                    "f",
                    "fn",
                    &[Backend::Cuda],
                    64,
                    1,
                    shard,
                    65536,
                    KvPrecision::F16,
                    FLASH,
                ),
                Backend::Cuda,
                53.55,
            ),
            (
                make_entry(
                    "g",
                    "q6",
                    &[Backend::Metal],
                    48,
                    1,
                    Q6_SIZE,
                    65536,
                    KvPrecision::Q8_0,
                    QWEN38,
                ),
                Backend::Metal,
                27.56,
            ),
            (widest, Backend::Metal, 56.05),
        ];
        for (item, backend, expected) in rows {
            assert_eq!(need(&item, backend).need_gib, Some(expected), "id={}", item.id);
        }

        let parts = need(&drafted, Backend::Cuda);
        assert_eq!(parts.method, SizingMethod::Formula);
        assert_eq!(parts.weights_gib, 16.45);
        assert_eq!(parts.context_gib, Some(1.0));
        assert_eq!(parts.compute_gib, Some(1.0));
        assert_eq!(parts.extras_gib, Some(2.9));

        let mut adapter = make_entry(
            "i",
            "q4",
            &[Backend::Cuda],
            32,
            2,
            Q4_SIZE,
            32768,
            KvPrecision::Q8_0,
            QWEN38,
        );
        adapter.lora_bytes = 318_802_304;
        assert_eq!(need(&adapter, Backend::Cuda).extras_gib, Some(0.3));

        let quarter = make_entry(
            "j",
            "q4",
            &[Backend::Cuda],
            24,
            1,
            Q4_SIZE,
            32768,
            KvPrecision::Q4_0,
            QWEN38,
        );
        assert_eq!(need(&quarter, Backend::Cuda).context_gib, Some(0.56));
    }

    #[test]
    fn test_budget_rules() {
        assert_eq!(budget(&gpu(23.99, Backend::Cuda)).usable_gib, 22.07);
        assert_eq!(budget(&gpu(12.0, Backend::Vulkan)).usable_gib, 10.5);
        assert_eq!(budget(&gpu(12.0, Backend::Cuda)).kind, MemoryKind::Vram);
        assert_eq!(budget(&processor(8.0)).usable_gib, 4.0);
        assert_eq!(budget(&processor(64.0)).usable_gib, 48.0);
        assert_eq!(budget(&processor(64.0)).kind, MemoryKind::Ram);

        let measured = budget(&mac(48.0, Some(37.44)));
        assert_eq!(measured.kind, MemoryKind::Unified);
        assert_eq!(measured.usable_gib, 36.44);
        assert_eq!(measured.overhead_gib, Some(14.0));

        let estimated = budget(&mac(16.0, None));
        assert_eq!(estimated.usable_gib, 9.56);
        assert_eq!(estimated.overhead_gib, Some(12.0));

        assert_eq!(budget(&mac(8.0, None)).overhead_gib, Some(9.5));

        let vram_budget = budget(&gpu(24.0, Backend::Cuda));
        assert!(vram_budget.overhead_gib.is_none());
        let json = serde_json::to_value(&vram_budget).unwrap();
        assert!(json.get("overhead_gib").is_none());
    }

    #[test]
    fn test_usable_memory_is_never_negative() {
        for ram in [0.0, 2.0, 3.9] {
            assert_eq!(budget(&processor(ram)).usable_gib, 0.0, "ram={ram}");
        }
        let undetected = rate(&small("a", "m", 0, 1, &[Backend::Cpu]), &processor(0.0)).sizing;
        assert_eq!(undetected.fit, Fit::No);
        assert!(undetected.arithmetic.contains("usable 0.00 of 0.00 GiB"));
        assert!(!undetected.arithmetic.contains('-'));
    }

    #[test]
    fn test_working_set_estimate() {
        assert_eq!(working_set_estimate(16.0), 10.56);
        assert_eq!(working_set_estimate(32.0), 21.12);
        assert_eq!(working_set_estimate(48.0), 36.0);
    }

    #[test]
    fn test_tier_gate_and_slack() {
        let item = small("a", "m", 32, 1, &[Backend::Cuda]);
        let below = rate(&item, &gpu(31.4, Backend::Cuda)).sizing;
        assert_eq!((below.fit, below.tier_ok), (Fit::No, false));
        let nominal = rate(&item, &gpu(31.84, Backend::Cuda)).sizing;
        assert_eq!((nominal.fit, nominal.tier_ok), (Fit::Comfortable, true));
        assert!(rate(&item, &gpu(31.5, Backend::Cuda)).sizing.tier_ok);
        assert!(!rate(&item, &gpu(31.49, Backend::Cuda)).sizing.tier_ok);
        let apple = small("b", "m", 32, 1, &[Backend::Metal]);
        assert!(!rate(&apple, &mac(31.4, None)).sizing.tier_ok);
    }

    #[test]
    fn test_system_memory_tier_allows_for_reserved_memory() {
        let item = small("a", "m", 32, 1, &[Backend::Cpu]);
        for (ram, expected) in [(32.0, true), (30.9, true), (30.0, true), (29.9, false)] {
            let sizing = rate(&item, &processor(ram)).sizing;
            assert_eq!(sizing.tier_ok, expected, "ram={ram}");
            assert_eq!(
                sizing.fit,
                if expected { Fit::Comfortable } else { Fit::No },
                "ram={ram}"
            );
        }
        let unread = Hardware {
            backend: Backend::Vulkan,
            ram_gib: 30.9,
            memory_gib: None,
            free_gib: None,
            working_set_gib: None,
            gpu_vendor: None,
            unknown: Vec::new(),
            notes: Vec::new(),
        };
        assert!(rate(&item, &unread).sizing.tier_ok);
        assert!(
            !rate(&small("b", "m", 32, 1, &[Backend::Cuda]), &gpu(30.9, Backend::Cuda))
                .sizing
                .tier_ok
        );
    }

    #[test]
    fn test_fit_levels() {
        let roomy = make_entry(
            "a",
            "q6",
            &[Backend::Metal],
            48,
            1,
            Q6_SIZE,
            65536,
            KvPrecision::Q8_0,
            QWEN38,
        );
        let s = rate(&roomy, &mac(48.0, Some(37.44))).sizing;
        assert_eq!((s.fit, s.need_gib), (Fit::Comfortable, Some(27.56)));

        let close = make_entry(
            "b",
            "q4",
            &[Backend::Metal],
            32,
            1,
            Q4_SIZE,
            32768,
            KvPrecision::Q8_0,
            QWEN38,
        );
        let s = rate(&close, &mac(32.0, None)).sizing;
        assert_eq!((s.fit, s.need_gib, s.usable_gib), (Fit::Tight, Some(19.45), 20.12));

        let over = make_entry(
            "c",
            "q4",
            &[Backend::Cuda],
            0,
            1,
            Q4_SIZE,
            32768,
            KvPrecision::Q8_0,
            QWEN38,
        );
        let s = rate(&over, &gpu(15.99, Backend::Cuda)).sizing;
        assert_eq!((s.fit, s.tier_ok), (Fit::No, true));

        let mut packed = make_entry(
            "d",
            "sq",
            &[Backend::Cuda],
            32,
            1,
            19_346_685_952,
            32768,
            KvPrecision::F16,
            QWEN38,
        );
        packed.memory_model = MemoryModel::Tier;
        let s = rate(&packed, &gpu(31.84, Backend::Cuda)).sizing;
        assert_eq!((s.fit, s.need_gib, s.method), (Fit::Listed, None, SizingMethod::Tier));

        let mut peak = make_entry(
            "e",
            "sq",
            &[Backend::Cuda],
            48,
            1,
            19_346_685_952,
            65536,
            KvPrecision::Fp8,
            QWEN38,
        );
        peak.memory_model = MemoryModel::Measured { need_gib: 27.32 };
        let known = rate(&peak, &gpu(48.0, Backend::Cuda)).sizing;
        assert_eq!(
            (known.fit, known.need_gib, known.method),
            (Fit::Comfortable, Some(27.32), SizingMethod::Measured)
        );
        assert!(known.context_gib.is_none());
        assert_eq!(rate(&peak, &gpu(28.0, Backend::Cuda)).sizing.fit, Fit::No);

        let mut exact = small("f", "m", 0, 1, &[Backend::Cuda]);
        exact.memory_model = MemoryModel::Measured { need_gib: 22.07 };
        assert_eq!(rate(&exact, &gpu(23.99, Backend::Cuda)).sizing.fit, Fit::Comfortable);
        let mut over_exact = exact.clone();
        over_exact.memory_model = MemoryModel::Measured { need_gib: 22.08 };
        assert_eq!(rate(&over_exact, &gpu(23.99, Backend::Cuda)).sizing.fit, Fit::No);

        let mut level = small("g", "m", 0, 1, &[Backend::Metal]);
        level.memory_model = MemoryModel::Measured { need_gib: 34.0 };
        assert_eq!(rate(&level, &mac(48.0, Some(37.44))).sizing.fit, Fit::Comfortable);
        let mut above = level.clone();
        above.memory_model = MemoryModel::Measured { need_gib: 34.01 };
        assert_eq!(rate(&above, &mac(48.0, Some(37.44))).sizing.fit, Fit::Tight);
    }

    #[test]
    fn test_arithmetic_text() {
        let mut drafted = make_entry(
            "a",
            "q4",
            &[Backend::Cuda],
            24,
            1,
            Q4_SIZE,
            32768,
            KvPrecision::Q8_0,
            QWEN38,
        );
        drafted.extras = vec![MemoryExtra {
            label: "MTP draft head".to_string(),
            gib: 2.9,
        }];
        let formula = rate(&drafted, &gpu(23.99, Backend::Cuda));
        assert_eq!(
            formula.sizing.arithmetic,
            "16.45 weights + 1.00 context + 1.00 compute + 2.90 extras = 21.35 GiB; \
             usable 22.07 of 23.99 GiB (GPU memory minus the larger of 1.5 GiB and 8%)"
        );

        let mut peak = make_entry(
            "b",
            "q4",
            &[Backend::Metal],
            36,
            1,
            Q4_SIZE,
            32768,
            KvPrecision::F16,
            QWEN38,
        );
        peak.memory_model = MemoryModel::Measured { need_gib: 24.06 };
        assert_eq!(
            rate(&peak, &mac(48.0, Some(37.44))).sizing.arithmetic,
            "24.06 GiB measured peak; usable 36.44 of 48.00 GiB \
             (Metal working set minus 1.0 GiB)"
        );

        let mut packed = make_entry(
            "c",
            "sq",
            &[Backend::Cuda],
            32,
            1,
            19_346_685_952,
            32768,
            KvPrecision::F16,
            QWEN38,
        );
        packed.memory_model = MemoryModel::Tier;
        assert_eq!(
            rate(&packed, &gpu(31.84, Backend::Cuda)).sizing.arithmetic,
            "listed for 32 GB; memory use was not recorded; usable 29.29 of 31.84 GiB \
             (GPU memory minus the larger of 1.5 GiB and 8%)"
        );

        let slow = rate(&small("d", "m", 0, 1, &[Backend::Cpu]), &processor(32.0)).sizing;
        assert!(slow
            .arithmetic
            .ends_with("(system memory minus the larger of 4.0 GiB and 25%)"));
    }

    // --- RankingTest ---

    #[test]
    fn test_order_and_distinct_models() {
        let entries = vec![
            small("low", "five", 0, 1, &[Backend::Cuda]),
            small("mid", "four", 8, 1, &[Backend::Cuda]),
            small("same-model", "one", 16, 1, &[Backend::Cuda]),
            small("other", "three", 16, 2, &[Backend::Cuda]),
            small("second", "two", 24, 2, &[Backend::Cuda]),
            small("first", "one", 24, 1, &[Backend::Cuda]),
            small("too-big", "six", 32, 1, &[Backend::Cuda]),
        ];
        let result = recommend(&gpu(23.99, Backend::Cuda), &entries, None);
        assert_eq!(ids(&result), vec!["first", "second", "other"]);
        assert_eq!(result.alternatives.len(), 2);
        assert_eq!(result.pick.as_ref().unwrap().sizing.fit, Fit::Comfortable);

        let tied = vec![
            small("b", "two", 24, 1, &[Backend::Cuda]),
            small("a", "one", 24, 1, &[Backend::Cuda]),
        ];
        assert_eq!(ids(&recommend(&gpu(23.99, Backend::Cuda), &tied, None)), vec!["a", "b"]);
        assert!(ids(&recommend(&gpu(23.99, Backend::Vulkan), &entries, None)).is_empty());
    }

    #[test]
    fn test_engines_filter() {
        let mut packed = small("strata", "sq", 32, 1, &[Backend::Cuda]);
        packed.engine = "Strata".to_string();
        packed.memory_model = MemoryModel::Tier;
        let entries = vec![
            packed.clone(),
            small("plain", "q4", 32, 2, &[Backend::Cuda]),
            small("lower", "iq3", 16, 1, &[Backend::Cuda]),
        ];
        let engines = ["Auto", "llama.cpp", "Custom"];
        let limited = recommend(&gpu(31.84, Backend::Cuda), &entries, Some(&engines));
        assert_eq!(ids(&limited), vec!["plain", "lower"]);
        for item in limited.pick.iter().chain(limited.alternatives.iter()) {
            assert_eq!(item.entry.engine, "llama.cpp");
        }
        assert_eq!(
            ids(&recommend(&gpu(31.84, Backend::Cuda), &entries, None)),
            vec!["strata", "plain", "lower"]
        );
        assert!(recommend(&gpu(31.84, Backend::Cuda), &[packed], Some(&engines))
            .pick
            .is_none());
    }

    #[test]
    fn test_try_fallback_and_no_pick() {
        let both = [Backend::Metal, Backend::Cpu];
        let mut bigger = make_entry(
            "9b",
            "9b",
            &both,
            16,
            1,
            5_680_522_464,
            32768,
            KvPrecision::F16,
            QWEN38,
        );
        bigger.memory_model = MemoryModel::Measured { need_gib: 8.57 };
        let mut smallest = make_entry(
            "4b",
            "4b",
            &both,
            0,
            1,
            SMALLEST_SIZE,
            32768,
            KvPrecision::F16,
            QWEN38,
        );
        smallest.memory_model = MemoryModel::Measured { need_gib: 5.96 };

        let result = recommend(&mac(8.0, None), &[bigger.clone(), smallest.clone()], None);
        assert_eq!(ids(&result), vec!["4b"]);
        assert_eq!(result.pick.as_ref().unwrap().sizing.fit, Fit::Try);
        assert!(result.alternatives.is_empty());

        let below_tier = recommend(
            &gpu(6.0, Backend::Cuda),
            &[small("a", "m", 8, 1, &[Backend::Cuda])],
            None,
        );
        let fallback = &below_tier.pick.as_ref().unwrap().sizing;
        assert_eq!((fallback.fit, fallback.tier_ok), (Fit::Try, false));

        let none = recommend(&processor(4.0), &[bigger, smallest], None);
        assert!(none.pick.is_none());
        assert!(none.alternatives.is_empty());
        assert!(none
            .reason
            .starts_with("No catalog model fits 4 GiB of system memory"));

        let mut half = make_entry(
            "h",
            "h",
            &[Backend::Cpu],
            0,
            1,
            3 * 1024 * 1024 * 1024,
            32768,
            KvPrecision::F16,
            QWEN38,
        );
        half.memory_model = MemoryModel::Measured { need_gib: 9.0 };
        let at_half = recommend(&processor(6.0), &[half.clone()], None);
        assert_eq!(at_half.pick.as_ref().unwrap().sizing.fit, Fit::Try);
        assert!(recommend(&processor(5.9), &[half], None).pick.is_none());

        let empty = recommend(&gpu(24.0, Backend::Cuda), &[], None);
        assert!(empty.pick.is_none());
        assert!(empty
            .reason
            .starts_with("No catalog model fits 24 GiB of GPU memory"));
    }

    #[test]
    fn test_unknown_gpu_memory_sizes_on_ram() {
        let hardware = Hardware {
            backend: Backend::Cuda,
            ram_gib: 32.0,
            memory_gib: None,
            free_gib: None,
            working_set_gib: None,
            gpu_vendor: Some("nvidia".to_string()),
            unknown: Vec::new(),
            notes: Vec::new(),
        };
        assert_eq!(sizing_backend(&hardware), Backend::Cpu);
        assert_eq!(sizing_backend(&gpu(24.0, Backend::Cuda)), Backend::Cuda);
        assert_eq!(sizing_backend(&mac(48.0, None)), Backend::Metal);

        let entries = vec![
            small("card-only", "big", 24, 1, &[Backend::Cuda]),
            small("processor", "9b", 32, 1, &[Backend::Cpu]),
            small("anything", "4b", 0, 1, &[Backend::Cuda, Backend::Cpu]),
        ];
        let result = recommend(&hardware, &entries, None);
        assert_eq!(ids(&result), vec!["processor", "anything"]);
        assert_eq!((result.backend, result.sizing_backend), (Backend::Cuda, Backend::Cpu));
        assert_eq!(result.budget.kind, MemoryKind::Ram);
        for item in result.pick.iter().chain(result.alternatives.iter()) {
            assert_eq!(item.sizing.fit, Fit::Unknown);
        }
        assert!(result.reason.contains("system memory"));

        let mut radeon = hardware;
        radeon.backend = Backend::Vulkan;
        radeon.gpu_vendor = Some("amd".to_string());
        assert_eq!(sizing_backend(&radeon), Backend::Cpu);
        let other = recommend(&radeon, &entries, None);
        assert_eq!(ids(&other), vec!["processor", "anything"]);
        assert_eq!((other.backend, other.sizing_backend), (Backend::Vulkan, Backend::Cpu));
    }

    #[test]
    fn test_recommend_does_not_mutate_inputs() {
        let mut hardware = gpu(23.99, Backend::Cuda);
        hardware.free_gib = Some(4.0);
        hardware.unknown = vec!["One.".to_string()];
        hardware.notes = vec!["Two.".to_string()];

        let mut first = make_entry(
            "a",
            "q4",
            &[Backend::Cuda],
            24,
            1,
            Q4_SIZE,
            32768,
            KvPrecision::Q8_0,
            QWEN38,
        );
        first.extras = vec![MemoryExtra {
            label: "Head".to_string(),
            gib: 2.9,
        }];
        let mut second = make_entry(
            "b",
            "iq3",
            &[Backend::Cuda],
            16,
            1,
            IQ3_SIZE,
            32768,
            KvPrecision::Q8_0,
            QWEN38,
        );
        second.licence_note = "Read the terms.".to_string();
        let third = make_entry(
            "c",
            "big",
            &[Backend::Cuda],
            48,
            1,
            29_047_086_048,
            131072,
            KvPrecision::F16,
            QWEN38,
        );
        let entries = vec![first, second, third];
        let before_hw = hardware.clone();
        let before_entries = entries.clone();

        let mut result = recommend(&hardware, &entries, None);
        result.pick.as_mut().unwrap().sizing.fit = Fit::Unknown;
        result.warnings.push("changed".to_string());

        assert_eq!(hardware, before_hw);
        assert_eq!(entries, before_entries);
    }

    // --- ReasonTest ---

    #[test]
    fn test_reason_forms() {
        let plain = make_entry(
            "a",
            "Qwen3.8-27B UD-IQ3_XXS",
            &[Backend::Cuda],
            16,
            1,
            IQ3_SIZE,
            32768,
            KvPrecision::Q8_0,
            QWEN38,
        );
        let fits = recommend(&gpu(15.99, Backend::Cuda), &[plain.clone()], None).reason;
        assert_eq!(
            fits,
            format!(
                "Fits this GPU: it needs about 12.2 GiB at 32K context, and a model can \
                 use 14.5 of the 16.0 GiB of GPU memory here. {SUGGESTED}"
            )
        );

        let mut proven = plain;
        proven.status = Status::Measured;
        proven.evidence = Some(Evidence::Path("results/a.json".to_string()));
        proven.measured_on = Some(RTX.to_string());
        let measured = recommend(&gpu(15.99, Backend::Cuda), &[proven], None).reason;
        assert_eq!(
            measured,
            "Fits this GPU: it needs about 12.2 GiB at 32K context, and a model can \
             use 14.5 of the 16.0 GiB of GPU memory here. This exact file was \
             measured on an RTX 5090 (32 GB) on Windows."
        );

        let mut packed = make_entry(
            "b",
            "Inkling 2 Mini SQ-20",
            &[Backend::Cuda],
            32,
            1,
            19_346_685_952,
            32768,
            KvPrecision::F16,
            QWEN38,
        );
        packed.memory_model = MemoryModel::Tier;
        packed.status = Status::Measured;
        packed.measured_on = Some(RTX.to_string());
        let listed = recommend(&gpu(31.84, Backend::Cuda), &[packed], None).reason;
        assert_eq!(
            listed,
            "Listed for 32 GB of GPU memory at 32K context, and this GPU has 31.8 GiB. \
             This exact file was measured on an RTX 5090 (32 GB) on Windows."
        );

        let tight_entry = make_entry(
            "c",
            "Qwen3.8-27B UD-Q4_K_XL",
            &[Backend::Metal],
            32,
            1,
            Q4_SIZE,
            32768,
            KvPrecision::Q8_0,
            QWEN38,
        );
        let tight = recommend(&mac(32.0, None), &[tight_entry], None).reason;
        assert_eq!(
            tight,
            format!(
                "A tight fit on this Mac: it needs an estimated 19.4 GiB at 32K context, \
                 and a model can use 20.1 of the 32.0 GiB of unified memory here. {SUGGESTED}"
            )
        );

        let smallest = make_entry(
            "d",
            "Qwen3.5-4B Q4_K_M",
            &[Backend::Cuda],
            8,
            1,
            SMALLEST_SIZE,
            16384,
            KvPrecision::F16,
            QWEN35,
        );
        let slow = recommend(&gpu(6.0, Backend::Cuda), &[smallest.clone()], None).reason;
        assert_eq!(
            slow,
            format!(
                "Even the smallest model in the catalog is listed for 8 GB of GPU memory \
                 and this GPU has 6.0 GiB, so close other apps before you start it. {SUGGESTED}"
            )
        );

        let nothing = recommend(&processor(4.0), &[smallest], None).reason;
        assert_eq!(
            nothing,
            "No catalog model fits 4 GiB of system memory, so use a hosted API or a \
             machine over SSH, or choose a file yourself in Advanced → Model library."
        );

        for text in [&fits, &measured, &listed, &tight, &slow, &nothing] {
            assert!(text.ends_with('.') && !text.ends_with(".."), "{text}");
            assert_eq!(
                text.contains("measured on"),
                text == &measured || text == &listed,
                "{text}"
            );
            assert!(text.matches(". ").count() <= 1, "{text}");
            assert!(!text.contains(';'), "{text}");
            assert!(!has_power_word(text), "{text}");
        }
    }

    #[test]
    fn test_apple_reason_states_peak_and_what_the_trial_showed() {
        let mut tested = make_entry(
            "a",
            "Qwen3.8-27B UD-Q4_K_XL",
            &[Backend::Metal],
            36,
            1,
            Q4_SIZE,
            32768,
            KvPrecision::F16,
            QWEN38,
        );
        tested.memory_model = MemoryModel::Measured { need_gib: 24.1 };
        let fits = "Fits this Mac with room to spare: its recorded peak is 24.1 GiB at 32K \
                    context, and a model can use 36.4 of the 48.0 GiB of unified memory here. ";

        let bare = recommend(&mac(48.0, Some(37.44)), &[tested.clone()], None).reason;
        assert_eq!(bare, format!("{fits}{SUGGESTED}"));

        let mut with_trial = tested.clone();
        with_trial.evidence = Some(trial_evidence());
        let tried = recommend(&mac(48.0, Some(37.44)), &[with_trial], None).reason;
        assert_eq!(tried, format!("{fits}{}", tried_text()));

        let mut no_call = tested.clone();
        no_call.evidence = Some(Evidence::Trial(TrialEvidence {
            machine: Some(MACHINE.to_string()),
            peak_memory_gib: Some(24.1),
            context: Some(32768),
            tool_call: Some("failed".to_string()),
            file: None,
        }));
        assert_eq!(
            recommend(&mac(48.0, Some(37.44)), &[no_call], None).reason,
            format!("{fits}A suggestion tested on an M3 Max 48 GB, where it loaded and answered.")
        );

        let odd_evidences: [Option<Evidence>; 4] = [
            Some(Evidence::Path("results/a.json".to_string())),
            Some(Evidence::Trial(TrialEvidence::default())),
            Some(Evidence::Trial(TrialEvidence {
                machine: Some(String::new()),
                peak_memory_gib: Some(24.1),
                context: Some(32768),
                tool_call: Some("passed".to_string()),
                file: None,
            })),
            None,
        ];
        for odd in odd_evidences {
            let mut unnamed = tested.clone();
            unnamed.evidence = odd;
            assert_eq!(recommend(&mac(48.0, Some(37.44)), &[unnamed], None).reason, bare);
        }

        let computed = make_entry(
            "b",
            "Qwen3.8-27B UD-Q6_K_XL",
            &[Backend::Metal],
            48,
            1,
            Q6_SIZE,
            65536,
            KvPrecision::Q8_0,
            QWEN38,
        );
        assert_eq!(
            recommend(&mac(48.0, Some(37.44)), &[computed], None).reason,
            format!(
                "Fits this Mac with room to spare: it needs an estimated 27.6 GiB at 64K \
                 context, and a model can use 36.4 of the 48.0 GiB of unified memory here. \
                 {SUGGESTED}"
            )
        );

        let mut nine = make_entry(
            "c",
            "Qwen3.5-9B Q4_K_M",
            &[Backend::Metal],
            16,
            1,
            5_680_522_464,
            32768,
            KvPrecision::F16,
            QWEN38,
        );
        nine.memory_model = MemoryModel::Measured { need_gib: 8.6 };
        nine.evidence = Some(trial_evidence());
        let tight = recommend(&mac(16.0, None), &[nine], None).reason;
        assert_eq!(
            tight,
            format!(
                "A tight fit on this Mac: its recorded peak is 8.6 GiB at 32K context, and \
                 a model can use 9.6 of the 16.0 GiB of unified memory here. {}",
                tried_text()
            )
        );

        let mut four = make_entry(
            "d",
            "Qwen3.5-4B Q4_K_M",
            &[Backend::Metal],
            0,
            1,
            SMALLEST_SIZE,
            32768,
            KvPrecision::F16,
            QWEN38,
        );
        four.memory_model = MemoryModel::Measured { need_gib: 5.9 };
        four.evidence = Some(trial_evidence());
        let slow = recommend(&mac(8.0, None), &[four], None).reason;
        assert_eq!(
            slow,
            format!(
                "Even the smallest model in the catalog is more than this Mac can \
                 comfortably hold, so close other apps before you start it: its recorded \
                 peak is 5.9 GiB at 32K context, and a model can use only 4.3 of the 8.0 \
                 GiB of unified memory here. {}",
                tried_text()
            )
        );

        let mut plugged = tested.clone();
        plugged.status = Status::Measured;
        plugged.evidence = Some(Evidence::Path("results/a.json".to_string()));
        plugged.measured_on = Some("an M3 Max".to_string());
        let proven = recommend(&mac(48.0, Some(37.44)), &[plugged], None).reason;
        assert!(proven.ends_with(" This exact file was measured on an M3 Max."));
        assert!(proven.contains("its recorded peak is 24.1 GiB"));
        assert!(!proven.contains("suggestion"));

        let mut discrete = tested;
        discrete.backends = vec![Backend::Cuda];
        discrete.min_memory_gib = 24;
        discrete.evidence = Some(trial_evidence());
        let elsewhere = recommend(&gpu(31.84, Backend::Cuda), &[discrete], None).reason;
        assert!(elsewhere.contains("it needs about 24.1 GiB"));
        assert!(!elsewhere.contains("recorded"));
        assert!(elsewhere.ends_with(SUGGESTED));

        for text in [&bare, &tried, &tight, &slow, &proven, &elsewhere] {
            assert!(!has_power_word(text), "{text}");
        }
    }

    #[test]
    fn test_slow_fallback_reason_survives_unknown_gpu_memory() {
        let smallest = make_entry(
            "d",
            "Qwen3.5-4B Q4_K_M",
            &[Backend::Vulkan, Backend::Cpu],
            0,
            1,
            SMALLEST_SIZE,
            16384,
            KvPrecision::F16,
            QWEN35,
        );
        let laptop = Hardware {
            backend: Backend::Vulkan,
            ram_gib: 7.0,
            memory_gib: None,
            free_gib: None,
            working_set_gib: None,
            gpu_vendor: Some("intel".to_string()),
            unknown: Vec::new(),
            notes: Vec::new(),
        };
        let result = recommend(&laptop, &[smallest.clone()], None);
        assert_eq!(result.pick.as_ref().unwrap().sizing.fit, Fit::Unknown);
        assert_eq!(
            result.reason,
            format!(
                "Even the smallest model in the catalog is more than this computer can \
                 comfortably hold, so close other apps before you start it: it needs about \
                 3.6 GiB at 16K context, and a model can use only 3.0 of the 7.0 GiB of \
                 system memory here. {SUGGESTED}"
            )
        );
        assert!(!has_power_word(&result.reason));

        let mut roomy_hw = laptop;
        roomy_hw.ram_gib = 16.0;
        let roomy = recommend(&roomy_hw, &[smallest], None);
        assert_eq!(roomy.pick.as_ref().unwrap().sizing.fit, Fit::Unknown);
        assert!(roomy.reason.starts_with(
            "Sized on system memory because the GPU memory could not be read: it \
             needs about 3.6 GiB at 16K context"
        ));

        let mut level = small("e", "Level", 0, 1, &[Backend::Cuda]);
        level.memory_model = MemoryModel::Measured { need_gib: 22.07 };
        let filled = recommend(&gpu(23.99, Backend::Cuda), &[level], None);
        assert_eq!(filled.pick.as_ref().unwrap().sizing.fit, Fit::Comfortable);
        assert!(filled.reason.contains("Fits this GPU: it needs about 22.1 GiB"));
    }

    #[test]
    fn test_reason_without_a_pick_names_the_memory_pool() {
        assert!(reason(None, &budget(&mac(8.0, None))).contains("8 GiB of unified memory"));
        assert!(reason(None, &budget(&gpu(11.99, Backend::Cuda))).contains("12 GiB of GPU memory"));
    }

    #[test]
    fn test_warnings() {
        let plain = make_entry(
            "a",
            "iq3",
            &[Backend::Cuda, Backend::Vulkan, Backend::Cpu, Backend::Metal],
            16,
            1,
            IQ3_SIZE,
            32768,
            KvPrecision::Q8_0,
            QWEN38,
        );

        let mut low_hw = gpu(15.99, Backend::Cuda);
        low_hw.free_gib = Some(12.0);
        let low = recommend(&low_hw, &[plain.clone()], None).warnings;
        assert_eq!(
            low,
            vec![
                "Only 12.0 GiB of GPU memory is free right now; close other GPU apps \
                 before you start this model."
            ]
        );

        let mut margin_hw = gpu(15.99, Backend::Cuda);
        margin_hw.free_gib = Some(13.0);
        let margin = recommend(&margin_hw, &[plain.clone()], None).warnings;
        assert_eq!(margin.len(), 1);
        assert!(margin[0].starts_with("Only 13.0 GiB of GPU memory is free"));

        let quiet = [
            {
                let mut h = gpu(15.99, Backend::Cuda);
                h.free_gib = Some(13.2);
                h
            },
            {
                let mut h = gpu(15.99, Backend::Cuda);
                h.free_gib = Some(13.18);
                h
            },
            gpu(15.99, Backend::Cuda),
            {
                let mut h = gpu(15.99, Backend::Vulkan);
                h.gpu_vendor = Some("amd".to_string());
                h
            },
            {
                let mut h = mac(32.0, None);
                h.free_gib = Some(2.0);
                h
            },
            {
                let mut h = processor(64.0);
                h.free_gib = Some(2.0);
                h
            },
            {
                let mut h = processor(64.0);
                h.gpu_vendor = Some("intel".to_string());
                h
            },
            Hardware {
                backend: Backend::Vulkan,
                ram_gib: 64.0,
                memory_gib: None,
                free_gib: None,
                working_set_gib: None,
                gpu_vendor: Some("intel".to_string()),
                unknown: Vec::new(),
                notes: Vec::new(),
            },
        ];
        for hw in quiet {
            assert!(recommend(&hw, &[plain.clone()], None).warnings.is_empty(), "{hw:?}");
        }

        let mut arc = gpu(15.99, Backend::Vulkan);
        arc.gpu_vendor = Some("intel".to_string());
        assert_eq!(
            recommend(&arc, &[plain.clone()], None).warnings,
            vec!["No Intel GPU has been tested with Agent Workbench."]
        );

        let mut noted = plain;
        noted.licence_note = "Read the model terms before you download.".to_string();
        let mut passed = gpu(15.99, Backend::Cuda);
        passed.unknown = vec!["Unknown fact.".to_string()];
        passed.notes = vec!["Other fact.".to_string()];
        assert_eq!(
            recommend(&passed, &[noted.clone()], None).warnings,
            vec![
                "Unknown fact.",
                "Other fact.",
                "Read the model terms before you download.",
            ]
        );

        let mut starved = gpu(4.0, Backend::Cuda);
        starved.free_gib = Some(0.5);
        starved.gpu_vendor = Some("intel".to_string());
        starved.unknown = vec!["Unknown fact.".to_string()];
        let mut huge = noted;
        huge.resident_bytes = 29_047_086_048;
        let without = recommend(&starved, &[huge], None);
        assert!(without.pick.is_none());
        assert_eq!(without.warnings, vec!["Unknown fact."]);
    }
}

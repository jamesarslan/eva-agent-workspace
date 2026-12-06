use std::path::Path;
use std::time::Duration;

use crate::probe::SystemProbe;
use crate::types::{round2, GpuInfo, GpuSource, GpuVendor, OsKind};

/// WSL fallback path for `nvidia-smi`.
pub const WSL_NVIDIA_SMI: &str = "/usr/lib/wsl/lib/nvidia-smi";

/// Arguments passed to `nvidia-smi` to query GPU name and memory in MiB.
pub const NVIDIA_SMI_ARGS: &[&str] = &[
    "--query-gpu=name,memory.total,memory.free",
    "--format=csv,noheader,nounits",
];

/// Timeout for `nvidia-smi` execution.
pub const NVIDIA_SMI_TIMEOUT: Duration = Duration::from_secs(5);

fn parse_mib_to_gib(raw: &str) -> Option<f64> {
    let mib: i64 = raw.trim().parse().ok()?;
    Some(round2(mib as f64 / 1024.0))
}

/// Parse CSV output from `nvidia-smi --query-gpu=name,memory.total,memory.free --format=csv,noheader,nounits`.
pub fn nvidia_smi_gpus(output: &str) -> Vec<GpuInfo> {
    let mut rows = Vec::new();
    for line in output.lines() {
        let mut parts = line.rsplitn(3, ',');
        let Some(free_s) = parts.next() else {
            continue;
        };
        let Some(total_s) = parts.next() else {
            continue;
        };
        let Some(name_s) = parts.next() else {
            continue;
        };
        let raw_name = name_s.trim();
        if raw_name.is_empty() {
            continue;
        }
        let name = if raw_name.to_ascii_uppercase().starts_with("NVIDIA") {
            raw_name.to_string()
        } else {
            format!("NVIDIA {raw_name}")
        };
        let total = parse_mib_to_gib(total_s);
        let free = parse_mib_to_gib(free_s);
        rows.push(GpuInfo::new(
            GpuVendor::Nvidia,
            name,
            total,
            free,
            GpuSource::NvidiaSmi,
            None,
            Some("nvidia".to_string()),
        ));
    }
    rows
}

/// Ordered candidate paths for the `nvidia-smi` executable.
pub fn nvidia_smi_candidates(
    os: OsKind,
    which_path: Option<&str>,
    program_files: Option<&str>,
) -> Vec<String> {
    let mut candidates = Vec::new();
    if let Some(p) = which_path {
        if !p.is_empty() {
            candidates.push(p.to_string());
        }
    }
    if os != OsKind::Windows {
        candidates.push(WSL_NVIDIA_SMI.to_string());
    } else if let Some(pf) = program_files {
        if !pf.is_empty() {
            let fallback = Path::new(pf)
                .join("NVIDIA Corporation")
                .join("NVSMI")
                .join("nvidia-smi.exe");
            candidates.push(fallback.to_string_lossy().into_owned());
        }
    }
    candidates
}

/// Locate and run `nvidia-smi` via `probe`. Returns empty string when the
/// binary is absent, times out, or exits non-zero.
pub fn query_nvidia_smi(probe: &dyn SystemProbe) -> String {
    let which = probe.which("nvidia-smi");
    let program_files = probe.env_var("ProgramFiles");
    let candidates = nvidia_smi_candidates(
        probe.os(),
        which.as_deref(),
        program_files.as_deref(),
    );
    let Some(exe) = candidates.iter().find(|c| probe.is_file(Path::new(c))) else {
        return String::new();
    };
    let argv = [exe.as_str(), NVIDIA_SMI_ARGS[0], NVIDIA_SMI_ARGS[1]];
    let out = probe.run_command(&argv, NVIDIA_SMI_TIMEOUT);
    if out.status == Some(0) {
        out.stdout
    } else {
        String::new()
    }
}

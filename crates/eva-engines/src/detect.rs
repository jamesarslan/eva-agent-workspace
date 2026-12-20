//! Hardware detection, backend choice, and Unsloth CUDA build selection.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::assets::{
    unsloth_cuda_builds, Asset, AssetCatalog, CudaBuild,
};
use crate::error::EngineError;
use crate::host::{Backend, EngineHost, System, Vendor, VULKAN_PATHS, WSL_NVIDIA_SMI};

/// Result of probing the current machine for managed engine support.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectResult {
    pub system: System,
    pub arch: String,
    pub supported: bool,
    pub backend: String,
    pub vendor: String,
    pub gpu: String,
    pub reason: String,
}

impl DetectResult {
    /// Parsed [`Backend`] if `supported` and `backend` is non-empty.
    pub fn parsed_backend(&self) -> Option<Backend> {
        self.backend.parse().ok()
    }
}

/// Run `nvidia-smi` with `args`, returning stdout on exit 0 or empty string on failure.
pub fn smi(host: &dyn EngineHost, args: &[&str]) -> String {
    let exe = host.which("nvidia-smi").or_else(|| {
        let wsl = Path::new(WSL_NVIDIA_SMI);
        host.file_exists(wsl).then(|| wsl.to_path_buf())
    });
    let Some(exe) = exe else {
        return String::new();
    };
    match host.run_command(&exe, args, &[], Duration::from_secs(5)) {
        Ok(out) if out.status == 0 => out.stdout,
        _ => String::new(),
    }
}

/// First non-empty GPU name reported by `nvidia-smi`, or empty string when unavailable.
pub fn nvidia_gpu(host: &dyn EngineHost) -> String {
    smi(host, &["--query-gpu=name", "--format=csv,noheader"])
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_string()
}

/// Parse compute capabilities (e.g. `8.9` -> `89`, sorted and deduplicated) and driver CUDA
/// `(major, minor)` version from `nvidia-smi`.
pub fn nvidia_cuda(host: &dyn EngineHost) -> (Vec<u16>, Option<(u32, u32)>) {
    let mut caps = BTreeSet::new();
    for line in smi(host, &["--query-gpu=compute_cap", "--format=csv,noheader"]).lines() {
        if let Some(sm) = parse_compute_cap(line) {
            caps.insert(sm);
        }
    }
    let version = parse_cuda_version(&smi(host, &[]));
    (caps.into_iter().collect(), version)
}

fn parse_compute_cap(line: &str) -> Option<u16> {
    let trimmed = line.trim();
    let (maj, min) = trimmed.split_once('.')?;
    if maj.is_empty()
        || maj.len() > 2
        || !maj.bytes().all(|b| b.is_ascii_digit())
        || min.len() != 1
        || !min.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let maj_n: u16 = maj.parse().ok()?;
    let min_n: u16 = min.parse().ok()?;
    Some(maj_n * 10 + min_n)
}

fn parse_cuda_version(text: &str) -> Option<(u32, u32)> {
    let marker = "CUDA Version:";
    let idx = text.find(marker)?;
    let rest = text[idx + marker.len()..].trim_start();
    let maj_end = rest
        .bytes()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if maj_end == 0 {
        return None;
    }
    let after_maj = &rest[maj_end..];
    let after_dot = after_maj.strip_prefix('.')?;
    let min_end = after_dot
        .bytes()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if min_end == 0 {
        return None;
    }
    let major = rest[..maj_end].parse().ok()?;
    let minor = after_dot[..min_end].parse().ok()?;
    Some((major, minor))
}

fn pci_vendor(code: &str) -> Option<Vendor> {
    match code {
        "10de" => Some(Vendor::Nvidia),
        "1002" => Some(Vendor::Amd),
        "8086" => Some(Vendor::Intel),
        _ => None,
    }
}

/// Scan `<root>/card*/device/vendor` on Linux and return detected GPU vendors.
pub fn linux_adapters_in(root: &Path) -> BTreeSet<Vendor> {
    let mut found = BTreeSet::new();
    let Ok(entries) = fs::read_dir(root) else {
        return found;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("card") {
            continue;
        }
        let vendor_file = entry.path().join("device").join("vendor");
        let Ok(raw) = fs::read_to_string(&vendor_file) else {
            continue;
        };
        let lower = raw.trim().to_ascii_lowercase();
        let code = lower.strip_prefix("0x").unwrap_or(&lower);
        if let Some(vendor) = pci_vendor(code) {
            found.insert(vendor);
        }
    }
    found
}

fn linux_adapter_name_in(root: &Path, target: Vendor) -> Option<String> {
    let Ok(entries) = fs::read_dir(root) else {
        return None;
    };
    let mut cards: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            name.starts_with("card").then(|| (name, entry.path()))
        })
        .collect();
    cards.sort_by(|a, b| a.0.cmp(&b.0));

    for (_, card_path) in cards {
        let device = card_path.join("device");
        let Ok(raw_vendor) = fs::read_to_string(device.join("vendor")) else {
            continue;
        };
        let lower = raw_vendor.trim().to_ascii_lowercase();
        let code = lower.strip_prefix("0x").unwrap_or(&lower);
        if pci_vendor(code) != Some(target) {
            continue;
        }
        for file in ["product_name", "marketing_name", "model"] {
            if let Ok(raw_name) = fs::read_to_string(device.join(file)) {
                let trimmed = raw_name.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

fn vulkan_device_matches_vendor(name: &str, vendor: Vendor) -> bool {
    let lower = name.to_ascii_lowercase();
    match vendor {
        Vendor::Amd => {
            lower.contains("amd")
                || lower.contains("radeon")
                || lower.contains("radv")
                || lower.contains("ati")
        }
        Vendor::Intel => {
            lower.contains("intel")
                || lower.contains("anv")
                || lower.contains("arc")
                || lower.contains("iris")
                || lower.contains("uhd")
        }
        Vendor::Nvidia => {
            lower.contains("nvidia")
                || lower.contains("geforce")
                || lower.contains("quadro")
                || lower.contains("tesla")
                || lower.contains("rtx")
                || lower.contains("gtx")
        }
        Vendor::Apple => lower.contains("apple"),
    }
}

fn parse_vulkan_device_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in text.lines() {
        if let Some(pos) = line.find("deviceName") {
            let rest = &line[pos + "deviceName".len()..];
            let trimmed = rest.trim_start();
            if let Some(after_eq) = trimmed.strip_prefix('=') {
                let name = after_eq.trim();
                if !name.is_empty() {
                    names.push(name.to_string());
                }
            }
        }
    }
    names
}

fn vulkan_gpu_name(host: &dyn EngineHost, target: Vendor) -> Option<String> {
    let exe = host.which("vulkaninfo")?;
    let out = host
        .run_command(&exe, &["--summary"], &[], Duration::from_secs(5))
        .ok()?;
    if out.status != 0 {
        return None;
    }
    let hardware: Vec<String> = parse_vulkan_device_names(&out.stdout)
        .into_iter()
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            !lower.contains("llvmpipe") && !lower.contains("swiftshader")
        })
        .collect();
    if let Some(matched) = hardware
        .iter()
        .find(|name| vulkan_device_matches_vendor(name, target))
    {
        return Some(matched.clone());
    }
    if hardware.len() == 1 {
        return hardware.into_iter().next();
    }
    None
}

fn fallback_gpu_name(vendor: Vendor) -> &'static str {
    match vendor {
        Vendor::Amd => "AMD graphics card",
        Vendor::Intel => "Intel graphics",
        Vendor::Nvidia => "NVIDIA graphics card",
        Vendor::Apple => "Apple Silicon",
    }
}

/// Extract GPU vendors from Windows `(MatchingDeviceId, DriverDesc)` rows.
pub fn vendors_from(rows: &[(String, String)]) -> BTreeSet<Vendor> {
    let mut found = BTreeSet::new();
    for (device, _) in rows {
        let lower = device.to_ascii_lowercase();
        let bytes = lower.as_bytes();
        let mut i = 0;
        while i + 8 <= bytes.len() {
            if &bytes[i..i + 4] == b"ven_" {
                if let Some(vendor) = pci_vendor(&lower[i + 4..i + 8]) {
                    found.insert(vendor);
                    break;
                }
            }
            i += 1;
        }
    }
    found
}

/// Check whether a Vulkan loader library is present for `system`.
pub fn vulkan_loader(host: &dyn EngineHost, system: System) -> bool {
    match system {
        System::Windows => {
            let base = host
                .env_var("SystemRoot")
                .unwrap_or_else(|| r"C:\Windows".to_string());
            let mut dll = PathBuf::from(base);
            dll.push("System32");
            dll.push("vulkan-1.dll");
            host.file_exists(&dll)
        }
        System::Linux => {
            if VULKAN_PATHS.iter().any(|p| host.path_exists(Path::new(p))) {
                return true;
            }
            host.linux_find_vulkan_library()
        }
        System::Macos => false,
    }
}

/// Pure backend selection given NVIDIA driver status, detected PCI vendors, and Vulkan loader.
pub fn choose_backend(
    _system: System,
    nvidia: bool,
    vendors: &BTreeSet<Vendor>,
    vulkan: bool,
) -> (Backend, Option<Vendor>, &'static str) {
    if nvidia {
        return (
            Backend::Cuda,
            Some(Vendor::Nvidia),
            "NVIDIA GPU detected, so the CUDA build is used.",
        );
    }
    if vendors.contains(&Vendor::Amd) && vulkan {
        return (
            Backend::Vulkan,
            Some(Vendor::Amd),
            "AMD GPU detected, so the Vulkan build is used.",
        );
    }
    if vendors.contains(&Vendor::Nvidia) && vulkan {
        return (
            Backend::Vulkan,
            Some(Vendor::Nvidia),
            "An NVIDIA GPU is present but its driver did not respond, so the Vulkan build is used; install the NVIDIA driver and run engine setup again to switch to CUDA.",
        );
    }
    if vendors.contains(&Vendor::Intel) && vulkan {
        return (
            Backend::Vulkan,
            Some(Vendor::Intel),
            "Intel GPU detected, so the Vulkan build is used.",
        );
    }
    if !vendors.is_empty() {
        let vendor = [Vendor::Amd, Vendor::Nvidia, Vendor::Intel]
            .into_iter()
            .find(|v| vendors.contains(v));
        return (
            Backend::Cpu,
            vendor,
            "A GPU was found but no Vulkan loader, so the CPU build is used; install the GPU driver (on Linux also the Vulkan loader package) and run engine setup again to use the GPU.",
        );
    }
    (
        Backend::Cpu,
        None,
        "No supported GPU was detected, so the CPU build is used.",
    )
}

/// Detect whether macOS x86_64 is running under Rosetta on Apple Silicon.
pub fn rosetta(host: &dyn EngineHost) -> bool {
    match host.run_command(
        Path::new("/usr/sbin/sysctl"),
        &["-n", "hw.optional.arm64"],
        &[],
        Duration::from_secs(2),
    ) {
        Ok(out) => out.stdout.trim() == "1",
        Err(_) => false,
    }
}

/// Detect the computer's OS, architecture, GPU, and recommended engine backend.
pub fn detect(host: &dyn EngineHost) -> DetectResult {
    let system = host.system();
    let arch = host.arch().to_ascii_lowercase();

    let unsupported = |reason: &str| DetectResult {
        system,
        arch: arch.clone(),
        supported: false,
        backend: String::new(),
        vendor: String::new(),
        gpu: String::new(),
        reason: reason.to_string(),
    };

    if system == System::Macos {
        if arch == "arm64" || arch == "aarch64" {
            return DetectResult {
                system,
                arch: "arm64".to_string(),
                supported: true,
                backend: Backend::Metal.as_str().to_string(),
                vendor: Vendor::Apple.as_str().to_string(),
                gpu: "Apple Silicon".to_string(),
                reason: "Apple Silicon detected, so the Metal build is used.".to_string(),
            };
        }
        if rosetta(host) {
            return unsupported(
                "This Python runs under Rosetta; open Agent Workbench with \"Launch Workbench.command\" in a native Terminal so the Metal engine can be installed.",
            );
        }
        return unsupported(
            "Managed engines need an Apple Silicon Mac; attach a running endpoint in Connections on this Mac instead.",
        );
    }

    if arch != "x86_64" && arch != "amd64" {
        return unsupported(
            "Managed engines cover Windows x64, Linux x86_64 and Apple Silicon; attach a running endpoint in Connections on this computer instead.",
        );
    }

    let mut gpu = nvidia_gpu(host);
    // A working CUDA driver already wins backend selection. Avoid launching a
    // process for every Windows display adapter when none can change the result.
    let rows = if gpu.is_empty() && system == System::Windows {
        host.windows_display_adapters()
    } else {
        Vec::new()
    };
    let vendors = if !gpu.is_empty() {
        BTreeSet::new()
    } else if system == System::Windows {
        vendors_from(&rows)
    } else {
        linux_adapters_in(&host.linux_drm_root())
    };
    let vulkan = gpu.is_empty() && vulkan_loader(host, system);
    let (backend, vendor, reason) = choose_backend(system, !gpu.is_empty(), &vendors, vulkan);

    if gpu.is_empty() {
        if let Some(target_vendor) = vendor {
            let detected_name = match system {
                System::Windows => rows.iter().find_map(|(dev, desc)| {
                    let trimmed = desc.trim();
                    (!trimmed.is_empty()
                        && vendors_from(&[(dev.clone(), desc.clone())]).contains(&target_vendor))
                    .then(|| trimmed.to_string())
                }),
                System::Linux => linux_adapter_name_in(&host.linux_drm_root(), target_vendor)
                    .or_else(|| vulkan_gpu_name(host, target_vendor)),
                System::Macos => None,
            };
            gpu = detected_name.unwrap_or_else(|| fallback_gpu_name(target_vendor).to_string());
        }
    }

    DetectResult {
        system,
        arch: "x86_64".to_string(),
        supported: true,
        backend: backend.as_str().to_string(),
        vendor: vendor.map_or_else(String::new, |v| v.as_str().to_string()),
        gpu,
        reason: reason.to_string(),
    }
}

/// Resolve an optional user-requested backend string (`None`, `""`, `"auto"`, or a backend name).
pub fn resolve_backend(
    host: &dyn EngineHost,
    requested: Option<&str>,
) -> Result<(Backend, String), EngineError> {
    resolve_detected(&detect(host), requested)
}

pub(crate) fn resolve_detected(
    found: &DetectResult,
    requested: Option<&str>,
) -> Result<(Backend, String), EngineError> {
    if !found.supported {
        return Err(EngineError::Unsupported(found.reason.clone()));
    }
    match requested {
        None | Some("") | Some("auto") => {
            let backend = found.parsed_backend().ok_or_else(|| {
                EngineError::Unsupported(found.reason.clone())
            })?;
            Ok((backend, found.reason.clone()))
        }
        Some(raw) => {
            let mac = found.system == System::Macos;
            let valid = match (mac, raw) {
                (true, "metal") => Some(Backend::Metal),
                (false, "cuda") => Some(Backend::Cuda),
                (false, "vulkan") => Some(Backend::Vulkan),
                (false, "cpu") => Some(Backend::Cpu),
                _ => None,
            };
            match valid {
                Some(backend) => Ok((
                    backend,
                    format!("The {} build is used because you chose it.", backend.label()),
                )),
                None => Err(EngineError::InvalidArgument(if mac {
                    "Only the Metal build runs on this Mac; leave the engine build on auto."
                        .to_string()
                } else {
                    "Choose auto, cuda, vulkan or cpu for the engine build.".to_string()
                })),
            }
        }
    }
}

/// Decide whether Strata should be included, and return any user-facing skip notes.
pub fn strata_choice(
    host: &dyn EngineHost,
    backend: Backend,
    system: System,
    strata: Option<bool>,
) -> (bool, Vec<String>) {
    if system == System::Macos || strata == Some(false) {
        return (false, Vec::new());
    }
    if backend != Backend::Cuda {
        let note = "Strata was skipped because it needs an NVIDIA GPU with the CUDA build.";
        return (
            false,
            if strata == Some(true) {
                vec![note.to_string()]
            } else {
                Vec::new()
            },
        );
    }
    if host.which("git").is_none() {
        return (
            false,
            vec![
                "Strata was skipped because Git is not installed; install Git and run engine setup again to add Strata.".to_string(),
            ],
        );
    }
    (true, Vec::new())
}

/// Unsloth CUDA runtime lines a driver supports, newest first.
pub fn cuda_lines(version: Option<(u32, u32)>) -> Vec<&'static str> {
    let Some((major, minor)) = version else {
        return Vec::new();
    };
    if major >= 13 {
        vec!["cuda13", "cuda12"]
    } else if (major, minor) >= (12, 4) {
        vec!["cuda12"]
    } else {
        Vec::new()
    }
}

/// Choose the narrowest Unsloth CUDA build covering every GPU compute capability, or portable.
pub fn unsloth_cuda(
    system: System,
    caps: &[u16],
    version: Option<(u32, u32)>,
) -> Option<CudaBuild> {
    let rows = unsloth_cuda_builds(system);
    for line in cuda_lines(version) {
        let fits: Vec<CudaBuild> = rows
            .iter()
            .copied()
            .filter(|b| {
                b.line == line
                    && if caps.is_empty() {
                        b.coverage == "portable"
                    } else {
                        caps.iter().all(|c| b.sms.contains(c))
                    }
            })
            .collect();
        let narrow: Vec<CudaBuild> = fits
            .iter()
            .copied()
            .filter(|b| b.coverage != "portable")
            .collect();
        let pool = if !narrow.is_empty() { narrow } else { fits };
        if let Some(best) = pool
            .into_iter()
            .min_by_key(|b| (b.max_sm - b.min_sm, b.max_sm))
        {
            return Some(best);
        }
    }
    None
}

/// Choose the Unsloth build assets, effective backend, and explanatory note.
pub fn unsloth_build(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    backend: Backend,
    system: System,
) -> (Vec<Asset>, Backend, String) {
    if backend != Backend::Cuda {
        let assets = catalog
            .unsloth
            .get(&(system, backend))
            .cloned()
            .unwrap_or_default();
        return (assets, backend, String::new());
    }
    let (caps, version) = nvidia_cuda(host);
    if let Some(build) = unsloth_cuda(system, &caps, version) {
        return (
            vec![build.asset.to_asset()],
            Backend::Cuda,
            format!(
                "Unsloth's {} {} build matches this NVIDIA GPU and driver.",
                build.line, build.coverage
            ),
        );
    }
    let other = if vulkan_loader(host, system) {
        Backend::Vulkan
    } else {
        Backend::Cpu
    };
    let assets = catalog
        .unsloth
        .get(&(system, other))
        .cloned()
        .unwrap_or_default();
    let note = format!(
        "No Unsloth CUDA build matches this NVIDIA GPU and driver, so its {} build is used; update the NVIDIA driver to use CUDA.",
        other.label()
    );
    (assets, other, note)
}

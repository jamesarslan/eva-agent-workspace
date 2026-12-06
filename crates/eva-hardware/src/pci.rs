use std::fs;
use std::path::Path;

use crate::types::{round2, GpuInfo, GpuSource, GpuVendor, GIB};

/// Standard locations of the Linux PCI IDs database.
pub const DEFAULT_PCI_IDS: &[&str] = &[
    "/usr/share/hwdata/pci.ids",
    "/usr/share/misc/pci.ids",
    "/usr/share/pci.ids",
];

fn read_text(path: &Path) -> String {
    match fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).trim().to_string(),
        Err(_) => String::new(),
    }
}

fn parse_gib_bytes(raw: &str) -> Option<f64> {
    let bytes: u64 = raw.trim().parse().ok()?;
    Some(round2(bytes as f64 / GIB))
}

fn is_valid_pci_id(pci_id: &str) -> bool {
    let bytes = pci_id.as_bytes();
    bytes.len() == 9
        && bytes[4] == b':'
        && bytes[..4].iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && bytes[5..].iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn extract_trailing_bracket(name: &str) -> &str {
    let trimmed = name.trim_end();
    if let Some(without_close) = trimmed.strip_suffix(']') {
        if let Some(open) = without_close.rfind('[') {
            let inner = &without_close[open + 1..];
            if !inner.is_empty() && !inner.contains(']') {
                return inner;
            }
        }
    }
    name
}

/// Look up a human-readable device name for a `vendor:device` PCI ID across the
/// given `pci.ids` database files. Returns an empty string if not found.
pub fn pci_name<P: AsRef<Path>>(pci_id: &str, files: &[P]) -> String {
    let Some((vendor, device)) = pci_id.split_once(':') else {
        return String::new();
    };
    let device_prefix = format!("\t{device}");
    for file in files {
        let text = read_text(file.as_ref());
        let mut inside = false;
        for line in text.lines() {
            if line.starts_with(vendor) {
                inside = true;
            } else if inside && line.starts_with(&device_prefix) {
                let raw = line
                    .split_once("  ")
                    .map(|(_, rest)| rest)
                    .unwrap_or(line)
                    .trim();
                return extract_trailing_bracket(raw).to_string();
            } else if inside {
                if let Some(first) = line.chars().next() {
                    if first != '\t' && first != '#' {
                        break;
                    }
                }
            }
        }
    }
    String::new()
}

/// Read Linux GPUs from a DRM sysfs directory (usually `/sys/class/drm`) and
/// resolve device names against `pci_id_files`.
pub fn linux_gpus<P: AsRef<Path>>(root: &Path, pci_id_files: &[P]) -> Vec<GpuInfo> {
    let entries = match fs::read_dir(root) {
        Ok(rd) => rd,
        Err(_) => return Vec::new(),
    };

    let mut cards: Vec<(String, std::path::PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains('-') {
            continue;
        }
        if let Some(rest) = name.strip_prefix("card") {
            if rest.as_bytes().first().is_some_and(|b| b.is_ascii_digit()) {
                cards.push((name, entry.path()));
            }
        }
    }
    cards.sort_by(|a, b| a.0.cmp(&b.0));

    let mut rows = Vec::new();
    for (_, card) in cards {
        let device = card.join("device");
        let uevent = read_text(&device.join("uevent"));
        let mut pci_id = String::new();
        let mut driver: Option<String> = None;
        for line in uevent.lines() {
            if let Some((k, v)) = line.split_once('=') {
                match k {
                    "PCI_ID" => pci_id = v.trim().to_ascii_lowercase(),
                    "DRIVER" => {
                        let trimmed = v.trim();
                        if !trimmed.is_empty() {
                            driver = Some(trimmed.to_string());
                        }
                    }
                    _ => {}
                }
            }
        }

        if !is_valid_pci_id(&pci_id) {
            continue;
        }
        let Some(vendor) = GpuVendor::from_pci_vendor(&pci_id[..4]) else {
            continue;
        };

        let label = vendor.label();
        let raw_name = pci_name(&pci_id, pci_id_files);
        let name = if raw_name.is_empty() {
            format!("{label} GPU ({pci_id})")
        } else if !raw_name.starts_with(label) {
            format!("{label} {raw_name}")
        } else {
            raw_name
        };

        let total = parse_gib_bytes(&read_text(&device.join("mem_info_vram_total")));
        let used = parse_gib_bytes(&read_text(&device.join("mem_info_vram_used")));
        let free = match (total, used) {
            (Some(t), Some(u)) => Some(round2(t - u)),
            _ => None,
        };

        rows.push(GpuInfo::new(
            vendor,
            name,
            total,
            free,
            GpuSource::Sysfs,
            Some(pci_id),
            driver,
        ));
    }
    rows
}

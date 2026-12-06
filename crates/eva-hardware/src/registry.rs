use std::collections::HashSet;

use crate::types::{round2, GpuInfo, GpuSource, GpuVendor, RegistryRow, RegistryValue, GIB};

/// Windows registry path for the display adapter class.
pub const DISPLAY_CLASS: &str =
    r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

/// Windows registry path for the first CPU description.
pub const CPU_KEY: &str = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";

/// Registry values inspected on each Windows display adapter subkey.
pub const REGISTRY_VALUES: &[&str] = &[
    "DriverDesc",
    "MatchingDeviceId",
    "HardwareInformation.qwMemorySize",
    "HardwareInformation.MemorySize",
];

const FOUR_GIB_CAP: u64 = 4095 * 1024 * 1024;

fn extract_ven_dev(text: &str) -> Option<(String, String, String)> {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i + 17 <= bytes.len() {
        if &bytes[i..i + 4] == b"ven_"
            && bytes[i + 4..i + 8].iter().all(|b| b.is_ascii_hexdigit())
            && &bytes[i + 8..i + 13] == b"&dev_"
            && bytes[i + 13..i + 17].iter().all(|b| b.is_ascii_hexdigit())
        {
            let ven = lower[i + 4..i + 8].to_string();
            let dev = lower[i + 13..i + 17].to_string();
            let full = lower[i..i + 17].to_string();
            return Some((full, ven, dev));
        }
        i += 1;
    }
    None
}

fn number_value(value: Option<&RegistryValue>, width: usize) -> Option<u64> {
    match value? {
        RegistryValue::Integer(n) => Some(*n),
        RegistryValue::Bytes(bytes) if bytes.len() >= width => {
            let mut buf = [0u8; 8];
            buf[..width].copy_from_slice(&bytes[..width]);
            Some(u64::from_le_bytes(buf))
        }
        _ => None,
    }
}

fn string_value(value: Option<&RegistryValue>) -> String {
    match value {
        Some(RegistryValue::String(s)) => s.clone(),
        Some(RegistryValue::Integer(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Convert Windows display adapter registry rows into [`GpuInfo`] records.
pub fn registry_gpus(rows: &[RegistryRow]) -> Vec<GpuInfo> {
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut found = Vec::new();
    for row in rows {
        let matching = string_value(row.get("MatchingDeviceId"));
        let Some((full_match, ven, dev)) = extract_ven_dev(&matching) else {
            continue;
        };
        let Some(vendor) = GpuVendor::from_pci_vendor(&ven) else {
            continue;
        };
        let name = string_value(row.get("DriverDesc")).trim().to_string();
        if name.is_empty() || !seen.insert((full_match, name.clone())) {
            continue;
        }
        let mut size = number_value(row.get("HardwareInformation.qwMemorySize"), 8);
        if size.is_none() {
            size = number_value(row.get("HardwareInformation.MemorySize"), 4);
            if let Some(s) = size {
                if s >= FOUR_GIB_CAP {
                    size = None;
                }
            }
        }
        let memory = size.filter(|&s| s > 0).map(|s| round2(s as f64 / GIB));
        let pci_id = format!("{ven}:{dev}");
        found.push(GpuInfo::new(
            vendor,
            name,
            memory,
            None,
            GpuSource::Registry,
            Some(pci_id),
            None,
        ));
    }
    found
}

fn parse_hex_bytes(hex: &str) -> Option<Vec<u8>> {
    let trimmed = hex.trim();
    if trimmed.is_empty() || trimmed.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(trimmed.len() / 2);
    let bytes = trimmed.as_bytes();
    for chunk in bytes.chunks_exact(2) {
        let pair = std::str::from_utf8(chunk).ok()?;
        let byte = u8::from_str_radix(pair, 16).ok()?;
        out.push(byte);
    }
    Some(out)
}

fn parse_reg_int(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        s.parse::<u64>().ok()
    }
}

/// Split a `reg.exe query` value line into `(name, reg_type, raw_value)`.
///
/// `reg.exe` prints value lines indented with 4 spaces and columns separated by
/// 4 spaces (or tabs).
fn parse_reg_value_line(line: &str) -> Option<(&str, &str, &str)> {
    let trimmed = line.trim_start();
    if trimmed.len() == line.len() || trimmed.is_empty() {
        return None;
    }
    for reg_type in [
        "REG_SZ",
        "REG_EXPAND_SZ",
        "REG_QWORD",
        "REG_DWORD",
        "REG_BINARY",
    ] {
        let marker = format!("    {reg_type}    ");
        if let Some((name, val)) = trimmed.split_once(&marker) {
            return Some((name.trim(), reg_type, val.trim()));
        }
        let tab_marker = format!("\t{reg_type}\t");
        if let Some((name, val)) = trimmed.split_once(&tab_marker) {
            return Some((name.trim(), reg_type, val.trim()));
        }
    }
    None
}

fn is_four_digits(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit())
}

/// Parse the output of `reg.exe query "HKLM\<DISPLAY_CLASS>" /s` into registry rows,
/// keeping only direct 4-digit driver subkeys (e.g. `0000`, `0001`) and the
/// values listed in [`REGISTRY_VALUES`].
pub fn parse_reg_query_display_class(output: &str) -> Vec<RegistryRow> {
    let class_prefix = format!(r"HKEY_LOCAL_MACHINE\{DISPLAY_CLASS}\").to_ascii_lowercase();
    let short_prefix = format!(r"HKLM\{DISPLAY_CLASS}\").to_ascii_lowercase();

    let mut rows: Vec<RegistryRow> = Vec::new();
    let mut current: Option<RegistryRow> = None;

    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if !line.starts_with(' ') && !line.starts_with('\t') {
            if let Some(row) = current.take() {
                rows.push(row);
            }
            let lower = line.trim().to_ascii_lowercase();
            let suffix = lower
                .strip_prefix(&class_prefix)
                .or_else(|| lower.strip_prefix(&short_prefix));
            if let Some(subkey) = suffix {
                if is_four_digits(subkey) {
                    current = Some(RegistryRow::new());
                }
            }
            continue;
        }

        let Some(row) = current.as_mut() else {
            continue;
        };
        let Some((name, reg_type, val)) = parse_reg_value_line(line) else {
            continue;
        };
        if !REGISTRY_VALUES.contains(&name) {
            continue;
        }
        let parsed = match reg_type {
            "REG_SZ" | "REG_EXPAND_SZ" => Some(RegistryValue::String(val.to_string())),
            "REG_DWORD" | "REG_QWORD" => parse_reg_int(val).map(RegistryValue::Integer),
            "REG_BINARY" => parse_hex_bytes(val).map(RegistryValue::Bytes),
            _ => None,
        };
        if let Some(v) = parsed {
            row.insert(name.to_string(), v);
        }
    }

    if let Some(row) = current.take() {
        rows.push(row);
    }
    rows
}

/// Parse the output of `reg.exe query "HKLM\<CPU_KEY>" /v ProcessorNameString`.
pub fn parse_reg_query_cpu_name(output: &str) -> String {
    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        if let Some((name, "REG_SZ" | "REG_EXPAND_SZ", val)) = parse_reg_value_line(line) {
            if name.eq_ignore_ascii_case("ProcessorNameString") {
                return val.trim().to_string();
            }
        }
    }
    String::new()
}

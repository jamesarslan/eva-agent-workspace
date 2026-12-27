//! Binary size reporting (`cargo run -p xtask -- sizes`).

use std::fs;
use std::path::Path;

use crate::runner::shipped_bins_for_os;

/// Size record for one built release binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinarySize {
    pub name: String,
    pub bytes: u64,
}

/// The system whose programs end like this.
pub(crate) fn os_of(exe_suffix: &str) -> &'static str {
    if exe_suffix.eq_ignore_ascii_case(".exe") { "windows" } else { std::env::consts::OS }
}

/// Read the sizes of the release binaries in `release_dir`.
pub fn collect_binary_sizes(release_dir: &Path, exe_suffix: &str) -> Result<Vec<BinarySize>, String> {
    let bins = shipped_bins_for_os(os_of(exe_suffix));
    let mut results = Vec::with_capacity(bins.len());
    for bin in bins {
        let file_name = format!("{bin}{exe_suffix}");
        let path = release_dir.join(&file_name);
        let meta = fs::metadata(&path)
            .map_err(|e| format!("could not stat `{}`: {e}", path.display()))?;
        results.push(BinarySize {
            name: file_name,
            bytes: meta.len(),
        });
    }
    Ok(results)
}

/// Format a byte count as a human-readable string (B, KiB, or MiB).
pub fn format_human_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= MIB {
        format!("{:.2} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// Format the full `sizes` report table.
pub fn format_sizes_report(sizes: &[BinarySize]) -> String {
    let mut out = String::new();
    let mut total = 0u64;
    for item in sizes {
        total += item.bytes;
        out.push_str(&format!(
            "{:<14} {:>10}  ({} bytes)\n",
            item.name,
            format_human_size(item.bytes),
            item.bytes
        ));
    }
    out.push_str(&format!(
        "{:<14} {:>10}  ({} bytes)\n",
        "total",
        format_human_size(total),
        total
    ));
    out
}

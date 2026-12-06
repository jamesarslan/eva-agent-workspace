//! On-disk model discovery: grouping split weight shards and excluding companion files.

use std::collections::BTreeMap;
use std::path::Path;

use crate::types::LibraryRow;
use crate::{CatalogFs, RealFs};

/// Directory names pruned while walking a model library folder.
pub const SKIP_DIRS: &[&str] = &[".cache", ".git", "node_modules"];

/// Returns `true` if a lowercased filename matches a companion file (vision projector, LoRA,
/// adapter, or Strata vision companion) rather than primary model weights.
///
/// Mirrors `COMPANION = re.compile(r"mmproj|vision\.strata|(^|[-_.])(lora|adapter|projector)([-_.]|$)")`.
pub(crate) fn is_companion(leaf_lower: &str) -> bool {
    if leaf_lower.contains("mmproj") || leaf_lower.contains("vision.strata") {
        return true;
    }
    let bytes = leaf_lower.as_bytes();
    for token in ["lora", "adapter", "projector"] {
        let mut start = 0;
        while let Some(offset) = leaf_lower[start..].find(token) {
            let idx = start + offset;
            let end = idx + token.len();
            let left_ok = idx == 0 || matches!(bytes[idx - 1], b'-' | b'_' | b'.');
            let right_ok = end == bytes.len() || matches!(bytes[end], b'-' | b'_' | b'.');
            if left_ok && right_ok {
                return true;
            }
            start = idx + 1;
        }
    }
    false
}

/// Parses a split GGUF shard filename matching `^(.*)-(\d{5})-of-(\d{5})(\.gguf)$` (case-insensitive).
///
/// Returns `(prefix, index, total_str, total, ext)`.
fn parse_shard(name: &str) -> Option<(&str, u32, &str, u32, &str)> {
    // Minimum length: "-00001-of-00001.gguf" = 20 bytes
    if name.len() < 20 {
        return None;
    }
    let ext_start = name.len() - 5;
    let ext = &name[ext_start..];
    if !ext.eq_ignore_ascii_case(".gguf") {
        return None;
    }
    let rest = &name[..ext_start];
    // rest must end with "-DDDDD-of-DDDDD" (15 ASCII bytes)
    if rest.len() < 15 {
        return None;
    }
    let split = rest.len() - 15;
    let tail = &rest[split..];
    let tail_bytes = tail.as_bytes();
    if tail_bytes[0] != b'-' {
        return None;
    }
    let index_str = &tail[1..6];
    let of_part = &tail[6..10];
    let total_str = &tail[10..15];
    if !of_part.eq_ignore_ascii_case("-of-") {
        return None;
    }
    if !index_str.bytes().all(|b| b.is_ascii_digit())
        || !total_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let index = index_str.parse::<u32>().ok()?;
    let total = total_str.parse::<u32>().ok()?;
    Some((&rest[..split], index, total_str, total, ext))
}

fn leaf_lower(name: &str) -> String {
    name.rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase()
}

/// Group split weights by directory and quant, excluding partial shard sets and companion files.
pub fn families<I, S>(files: I) -> Vec<LibraryRow>
where
    I: IntoIterator<Item = (S, u64)>,
    S: Into<String>,
{
    let entries: BTreeMap<String, u64> = files
        .into_iter()
        .map(|(name, size)| (name.into(), size))
        .collect();

    let mut rows = Vec::new();
    for (name, _) in &entries {
        let leaf = leaf_lower(name);
        if is_companion(&leaf) {
            continue;
        }
        if !(leaf.ends_with(".gguf") || leaf.ends_with(".gguf_file") || leaf.ends_with(".strata")) {
            continue;
        }
        let group = if let Some((prefix, index, total_str, total, ext)) = parse_shard(name) {
            if index != 1 {
                continue;
            }
            let parts: Vec<String> = (1..=total)
                .map(|i| format!("{prefix}-{i:05}-of-{total_str}{ext}"))
                .collect();
            if parts.iter().any(|part| !entries.contains_key(part)) {
                continue;
            }
            parts
        } else {
            vec![name.clone()]
        };
        let bytes = group.iter().map(|part| entries[part]).sum();
        rows.push(LibraryRow {
            path: name.clone(),
            files: group,
            bytes,
        });
    }
    rows
}

/// Discover model weight files in `folder` using the real filesystem.
pub fn discover(folder: impl AsRef<Path>) -> Vec<LibraryRow> {
    discover_with_fs(folder.as_ref(), &RealFs)
}

/// Discover model weight files in `folder` using a provided [`CatalogFs`].
pub fn discover_with_fs(folder: &Path, fs: &dyn CatalogFs) -> Vec<LibraryRow> {
    let found = fs.walk_files(folder, SKIP_DIRS);
    families(found)
}

/// Return discovered model rows for `folder`, or an empty list if `folder` is not a directory.
pub fn library_rows(folder: impl AsRef<Path>) -> Vec<LibraryRow> {
    library_rows_with_fs(folder.as_ref(), &RealFs)
}

/// Return discovered model rows for `folder` using a provided [`CatalogFs`].
pub fn library_rows_with_fs(folder: &Path, fs: &dyn CatalogFs) -> Vec<LibraryRow> {
    if fs.is_dir(folder) {
        discover_with_fs(folder, fs)
    } else {
        Vec::new()
    }
}

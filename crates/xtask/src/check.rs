//! Verification of built release bundles (`dist --check <bundle>`).

use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use tar::{Archive as TarArchive, EntryType};
use zip::ZipArchive;

use crate::archive::{sha256_hex, ArchiveFormat};
use crate::notices::NOTICES_FILENAME;

/// Allowed optional licence filenames at the root of a bundle.
pub const LICENCE_FILENAMES: [&str; 6] = [
    "LICENSE",
    "LICENCE",
    "LICENSE.txt",
    "LICENSE.md",
    "LICENCE.txt",
    "LICENCE.md",
];

#[derive(Debug)]
struct InspectedEntry {
    size: u64,
    mode: Option<u32>,
    is_regular: bool,
    sha256: String,
    text: Option<String>,
}

fn should_capture_text(path: &str) -> bool {
    matches!(path, "SHA256SUMS" | "install.sh" | "install.ps1")
}

fn hash_and_maybe_read<R: Read>(
    mut reader: R,
    capture_text: bool,
    path: &str,
) -> Result<(String, Option<String>), String> {
    let mut hasher = Sha256::new();
    let mut text_buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = reader
            .read(&mut chunk)
            .map_err(|e| format!("Could not read entry `{path}`: {e}."))?;
        if n == 0 {
            break;
        }
        hasher.update(&chunk[..n]);
        if capture_text {
            text_buf.extend_from_slice(&chunk[..n]);
        }
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    let text = if capture_text {
        Some(
            String::from_utf8(text_buf)
                .map_err(|_| format!("Bundle file `{path}` is not valid UTF-8."))?,
        )
    } else {
        None
    };
    Ok((hex, text))
}

/// Verify a release bundle at `bundle_path`.
///
/// Checks:
/// 1. `<bundle>.sha256` exists, is well-formed, and matches the bundle's SHA-256 digest.
/// 2. The four shipped binaries are present in `bin/`, non-empty, and executable.
/// 3. `README.txt`, `VERSION` and `THIRD-PARTY-NOTICES.txt` are present and non-empty.
/// 4. At most one recognised licence file may be present (non-empty).
/// 5. Nothing else (no extra files, directories, symlinks, or duplicates) is inside.
///
/// Returns `Ok(())` or a single-sentence error message.
pub fn check_bundle(bundle_path: &Path) -> Result<(), String> {
    if !bundle_path.is_file() {
        return Err(format!(
            "Bundle file `{}` does not exist.",
            bundle_path.display()
        ));
    }

    let filename = bundle_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Bundle path does not have a valid file name.".to_string())?;

    let format = ArchiveFormat::from_filename(filename).ok_or_else(|| {
        format!("Bundle `{filename}` must end with `.tar.gz` or `.zip`.")
    })?;
    let top_dir = filename
        .strip_suffix(format.extension())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Bundle `{filename}` has an invalid archive name."))?;
    let expected_prefix = format!("{top_dir}/");

    let bundle_bytes = fs::read(bundle_path)
        .map_err(|e| format!("Could not read bundle `{}`: {e}.", bundle_path.display()))?;

    verify_sha256_sidecar(bundle_path, filename, &bundle_bytes)?;

    let entries = match format {
        ArchiveFormat::TarGz => inspect_tar_gz(&bundle_bytes, &expected_prefix)?,
        ArchiveFormat::Zip => inspect_zip(&bundle_bytes, &expected_prefix)?,
    };

    verify_entries(format, &entries)
}

fn verify_sha256_sidecar(
    bundle_path: &Path,
    expected_filename: &str,
    bundle_bytes: &[u8],
) -> Result<(), String> {
    let mut sidecar_os = bundle_path.as_os_str().to_os_string();
    sidecar_os.push(".sha256");
    let sidecar_path = Path::new(&sidecar_os);

    if !sidecar_path.is_file() {
        return Err(format!(
            "Missing checksum file `{}` next to the bundle.",
            sidecar_path.display()
        ));
    }

    let sidecar_text = fs::read_to_string(sidecar_path).map_err(|e| {
        format!(
            "Could not read checksum file `{}`: {e}.",
            sidecar_path.display()
        )
    })?;

    let line = sidecar_text
        .lines()
        .find(|l| !l.trim().is_empty())
        .ok_or_else(|| "Checksum file is empty.".to_string())?;

    let mut parts = line.split_whitespace();
    let expected_hex = parts
        .next()
        .ok_or_else(|| "Checksum file does not contain a SHA-256 digest.".to_string())?;
    let listed_name = parts
        .next()
        .ok_or_else(|| "Checksum file does not list the bundle file name.".to_string())?;
    let listed_name = listed_name.trim_start_matches('*');

    if expected_hex.len() != 64 || !expected_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Checksum file contains an invalid SHA-256 digest.".to_string());
    }
    if listed_name != expected_filename {
        return Err(format!(
            "Checksum file names `{listed_name}` instead of `{expected_filename}`."
        ));
    }

    let actual_hex = sha256_hex(bundle_bytes);
    if !actual_hex.eq_ignore_ascii_case(expected_hex) {
        return Err(format!(
            "Bundle checksum mismatch: expected {expected_hex}, got {actual_hex}."
        ));
    }

    Ok(())
}

fn strip_top_folder<'a>(path: &'a str, expected_prefix: &str) -> Result<&'a str, String> {
    if let Some(inner) = path.strip_prefix(expected_prefix) {
        Ok(inner)
    } else if !path.contains('/') || path.starts_with("bin/") {
        Err("This archive was made by an older version and has no top folder.".to_string())
    } else {
        Err(format!(
            "Archive entry `{path}` is not inside top folder `{expected_prefix}`."
        ))
    }
}

fn inspect_tar_gz(
    bytes: &[u8],
    expected_prefix: &str,
) -> Result<BTreeMap<String, InspectedEntry>, String> {
    let decoder = GzDecoder::new(Cursor::new(bytes));
    let mut archive = TarArchive::new(decoder);
    let mut map = BTreeMap::new();

    let entries = archive
        .entries()
        .map_err(|e| format!("Could not read tar.gz entries: {e}."))?;

    for item in entries {
        let mut entry = item.map_err(|e| format!("Corrupt entry in tar.gz archive: {e}."))?;
        let path = entry
            .path()
            .map_err(|e| format!("Invalid path in tar.gz archive: {e}."))?
            .to_string_lossy()
            .into_owned();
        let inner = strip_top_folder(&path, expected_prefix)?;
        let entry_type = entry.header().entry_type();
        let is_regular = entry_type == EntryType::Regular || entry_type == EntryType::GNUSparse;
        if !is_regular || inner.is_empty() {
            return Err(format!("Archive contains non-file entry `{path}`."));
        }
        let mode = entry.header().mode().ok();
        let size = entry.header().size().unwrap_or(0);
        let (sha256, text) = hash_and_maybe_read(&mut entry, should_capture_text(inner), &path)?;

        if map
            .insert(
                inner.to_string(),
                InspectedEntry {
                    size,
                    mode,
                    is_regular,
                    sha256,
                    text,
                },
            )
            .is_some()
        {
            return Err(format!("Archive contains duplicate entry `{path}`."));
        }
    }

    Ok(map)
}

fn inspect_zip(
    bytes: &[u8],
    expected_prefix: &str,
) -> Result<BTreeMap<String, InspectedEntry>, String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("Could not read zip archive: {e}."))?;
    let mut map = BTreeMap::new();

    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| format!("Corrupt entry in zip archive: {e}."))?;
        let path = file
            .name()
            .map_err(|e| format!("Unreadable entry name in zip archive: {e}."))?
            .to_string();
        let inner = strip_top_folder(&path, expected_prefix)?;
        let is_regular = file.is_file();
        if !is_regular || inner.is_empty() {
            return Err(format!("Archive contains non-file entry `{path}`."));
        }
        let mode = file.unix_mode();
        let size = file.size();
        let (sha256, text) = hash_and_maybe_read(&mut file, should_capture_text(inner), &path)?;

        if map
            .insert(
                inner.to_string(),
                InspectedEntry {
                    size,
                    mode,
                    is_regular,
                    sha256,
                    text,
                },
            )
            .is_some()
        {
            return Err(format!("Archive contains duplicate entry `{path}`."));
        }
    }

    Ok(map)
}

fn verify_entries(
    format: ArchiveFormat,
    entries: &BTreeMap<String, InspectedEntry>,
) -> Result<(), String> {
    // Reject non-regular entries (directories, symlinks, etc.).
    for (path, info) in entries {
        if !info.is_regular {
            return Err(format!("Archive contains non-file entry `{path}`."));
        }
    }

    // Determine expected binary paths: .tar.gz uses Unix names; .zip accepts Windows .exe (including eva-tray.exe) or plain names.
    let use_exe = format == ArchiveFormat::Zip
        && entries.contains_key("bin/eva.exe");
    let mut expected_bins: Vec<&str> = if use_exe {
        vec![
            "bin/eva.exe",
            "bin/eva-d.exe",
            "bin/eva-tray.exe",
            "bin/wb.exe",
            "bin/eva-evals.exe",
        ]
    } else {
        vec!["bin/eva", "bin/eva-d", "bin/wb", "bin/eva-evals"]
    };
    // The script of all systems names the programs that every bundle has, and takes the one for a
    // Mac along when it is there.
    let for_all = expected_bins.clone();
    if format == ArchiveFormat::TarGz && entries.contains_key("bin/eva-ears") {
        expected_bins.push("bin/eva-ears");
    }

    for &bin in &expected_bins {
        let entry = entries
            .get(bin)
            .ok_or_else(|| format!("Bundle is missing required binary `{bin}`."))?;
        if entry.size == 0 {
            return Err(format!("Binary `{bin}` in bundle is empty."));
        }
        match entry.mode {
            Some(mode) if (mode & 0o111) != 0 => {}
            Some(mode) => {
                return Err(format!(
                    "Binary `{bin}` is not executable (mode {:04o}).",
                    mode & 0o7777
                ));
            }
            None => {
                return Err(format!(
                    "Binary `{bin}` is missing executable permission metadata."
                ));
            }
        }
    }

    for text in ["README.txt", "VERSION", "SHA256SUMS", NOTICES_FILENAME] {
        let entry = entries
            .get(text)
            .ok_or_else(|| format!("Bundle is missing required file `{text}`."))?;
        if entry.size == 0 {
            return Err(format!("Required file `{text}` in bundle is empty."));
        }
    }

    // Verify the platform install script is present, exclusive, runnable on Unix, and lists exact bundle programs.
    let (expected_script, forbidden_script) = match format {
        ArchiveFormat::TarGz => ("install.sh", "install.ps1"),
        ArchiveFormat::Zip => ("install.ps1", "install.sh"),
    };
    if entries.contains_key(forbidden_script) {
        return Err(format!(
            "Bundle contains wrong-platform install script `{forbidden_script}`."
        ));
    }
    let script_entry = entries
        .get(expected_script)
        .ok_or_else(|| format!("Bundle is missing required install script `{expected_script}`."))?;
    if script_entry.size == 0 {
        return Err(format!("Install script `{expected_script}` in bundle is empty."));
    }
    if format == ArchiveFormat::TarGz {
        match script_entry.mode {
            Some(mode) if (mode & 0o111) != 0 => {}
            Some(mode) => {
                return Err(format!(
                    "Install script `{expected_script}` is not executable (mode {:04o}).",
                    mode & 0o7777
                ));
            }
            None => {
                return Err(format!(
                    "Install script `{expected_script}` is missing executable permission metadata."
                ));
            }
        }
    }

    let script_text = script_entry
        .text
        .as_deref()
        .ok_or_else(|| format!("Could not read install script `{expected_script}`."))?;
    let declared_programs = match format {
        ArchiveFormat::TarGz => parse_sh_programs(script_text)?,
        ArchiveFormat::Zip => parse_ps1_programs(script_text)?,
    };
    let mut expected_program_names: Vec<String> = for_all
        .iter()
        .map(|p| p.strip_prefix("bin/").unwrap_or(p).to_string())
        .collect();
    expected_program_names.sort();
    let mut declared_sorted = declared_programs.clone();
    declared_sorted.sort();
    if declared_sorted != expected_program_names {
        return Err(format!(
            "Install script `{expected_script}` lists programs {:?} instead of {:?}.",
            declared_programs, expected_program_names
        ));
    }

    // Verify SHA256SUMS covers all binaries and the install script, and every listed digest matches.
    let sums_text = entries["SHA256SUMS"]
        .text
        .as_deref()
        .ok_or_else(|| "Could not read `SHA256SUMS`.".to_string())?;
    verify_in_bundle_sha256sums(sums_text, entries, &expected_bins, expected_script)?;

    // Ensure nothing unexpected is inside (the 4 binaries, install script, SHA256SUMS, README.txt, VERSION, the third-party notices, and at most one licence file).
    let mut licence_count = 0usize;
    for (path, info) in entries {
        if expected_bins.contains(&path.as_str())
            || path == "README.txt"
            || path == "VERSION"
            || path == "SHA256SUMS"
            || path == NOTICES_FILENAME
            || path == expected_script
        {
            continue;
        }
        if LICENCE_FILENAMES.contains(&path.as_str()) {
            licence_count += 1;
            if licence_count > 1 {
                return Err("Bundle contains more than one licence file.".to_string());
            }
            if info.size == 0 {
                return Err(format!("Licence file `{path}` in bundle is empty."));
            }
            continue;
        }
        return Err(format!("Bundle contains unexpected file `{path}`."));
    }

    Ok(())
}

fn parse_sh_programs(script: &str) -> Result<Vec<String>, String> {
    for line in script.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("PROGRAMS=\"") {
            if let Some(inner) = rest.strip_suffix('"') {
                let items: Vec<String> = inner
                    .split_whitespace()
                    .map(|s| s.to_string())
                    .collect();
                if !items.is_empty() {
                    return Ok(items);
                }
            }
        }
    }
    Err("Install script `install.sh` does not declare a `PROGRAMS` list.".to_string())
}

fn parse_ps1_programs(script: &str) -> Result<Vec<String>, String> {
    for line in script.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("$Programs") {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('=') {
                let rest = rest.trim();
                if let Some(inner) = rest.strip_prefix("@(").and_then(|s| s.strip_suffix(')')) {
                    let items: Vec<String> = inner
                        .split(',')
                        .map(|s| s.trim().trim_matches(|c| c == '\'' || c == '"').to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if !items.is_empty() {
                        return Ok(items);
                    }
                }
            }
        }
    }
    Err("Install script `install.ps1` does not declare a `$Programs` list.".to_string())
}

fn verify_in_bundle_sha256sums(
    sums_text: &str,
    entries: &BTreeMap<String, InspectedEntry>,
    expected_bins: &[&str],
    expected_script: &str,
) -> Result<(), String> {
    let mut listed: BTreeMap<String, String> = BTreeMap::new();
    for raw_line in sums_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let hex = parts
            .next()
            .ok_or_else(|| "SHA256SUMS contains a line without a digest.".to_string())?;
        let path = parts
            .next()
            .ok_or_else(|| "SHA256SUMS contains a line without a file path.".to_string())?
            .trim_start_matches('*');
        if parts.next().is_some() {
            return Err(format!("SHA256SUMS contains malformed line `{line}`."));
        }
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!(
                "SHA256SUMS contains an invalid SHA-256 digest for `{path}`."
            ));
        }
        if listed.insert(path.to_string(), hex.to_string()).is_some() {
            return Err(format!("SHA256SUMS lists `{path}` more than once."));
        }
    }

    for &bin in expected_bins {
        if !listed.contains_key(bin) {
            return Err(format!("SHA256SUMS does not cover required binary `{bin}`."));
        }
    }
    if !listed.contains_key(expected_script) {
        return Err(format!(
            "SHA256SUMS does not cover install script `{expected_script}`."
        ));
    }

    for (path, expected_hex) in &listed {
        let entry = entries
            .get(path)
            .ok_or_else(|| format!("SHA256SUMS references missing file `{path}`."))?;
        if !entry.sha256.eq_ignore_ascii_case(expected_hex) {
            return Err(format!(
                "SHA256SUMS mismatch for `{path}`: expected {expected_hex}, got {}.",
                entry.sha256
            ));
        }
    }

    Ok(())
}

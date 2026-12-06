//! Safe archive extraction (`.zip` and `.tar.gz`), scratch cleanup, and folder replacement.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use flate2::read::GzDecoder;
use tar::{Archive, EntryType};
use zip::ZipArchive;

use crate::assets::{program_for_repo, Asset};
use crate::error::EngineError;
use crate::host::{contains_file_named, EngineHost, System};
use crate::plan::{complete, marker};

const COPY_BUF_SIZE: usize = 64 * 1024;

fn unsafe_archive_err(name: &str) -> EngineError {
    EngineError::Archive(format!(
        "{name} is not an archive that can be unpacked safely and was not installed; report this before trying again."
    ))
}

fn unpack_fs_err(name: &str, folder: &Path) -> EngineError {
    EngineError::Filesystem(format!(
        "Could not unpack {name} into {}; free up disk space, close programs using that folder, and run engine setup again.",
        folder.display()
    ))
}

/// Validate and normalize an archive entry path so it can never escape `folder`.
fn safe_relative_path(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() || raw.contains('\0') {
        return None;
    }
    // Reject Windows drive prefixes or rooted paths even on Unix.
    if raw.starts_with('/') || raw.starts_with('\\') {
        return None;
    }
    if raw.as_bytes().len() >= 2 && raw.as_bytes()[1] == b':' {
        return None;
    }

    let mut clean = PathBuf::new();
    for segment in raw.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return None;
        }
        clean.push(segment);
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

/// Validate a symlink target relative to the symlink's parent directory inside the archive root.
///
/// Rejects absolute paths, Windows drive prefixes, and any relative traversal that escapes the
/// archive root.
fn validate_symlink_target(link_rel_path: &Path, target: &str) -> Option<PathBuf> {
    if target.is_empty() || target.contains('\0') {
        return None;
    }
    if target.starts_with('/') || target.starts_with('\\') {
        return None;
    }
    if target.as_bytes().len() >= 2 && target.as_bytes()[1] == b':' {
        return None;
    }

    let mut stack: Vec<String> = Vec::new();
    if let Some(parent) = link_rel_path.parent() {
        for comp in parent.components() {
            if let Component::Normal(seg) = comp {
                stack.push(seg.to_string_lossy().into_owned());
            }
        }
    }

    for seg in target.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            stack.pop()?;
        } else {
            stack.push(seg.to_string());
        }
    }

    let mut target_path = PathBuf::new();
    for seg in target.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        target_path.push(seg);
    }
    if target_path.as_os_str().is_empty() {
        None
    } else {
        Some(target_path)
    }
}

/// Verify that `parent` (once created) resolves inside `canonical_root` with no symlink escape.
fn ensure_safe_parent(canonical_root: &Path, dest: &Path, name: &str, folder: &Path) -> Result<(), EngineError> {
    let Some(parent) = dest.parent() else {
        return Err(unsafe_archive_err(name));
    };
    fs::create_dir_all(parent).map_err(|_| unpack_fs_err(name, folder))?;
    let canonical_parent = fs::canonicalize(parent).map_err(|_| unpack_fs_err(name, folder))?;
    if !canonical_parent.starts_with(canonical_root) {
        return Err(unsafe_archive_err(name));
    }
    Ok(())
}

/// Copy bytes from an archive entry reader to an output file, distinguishing archive read
/// failures (corrupt/truncated) from filesystem write failures (disk full/permissions).
fn copy_entry<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    name: &str,
    folder: &Path,
) -> Result<(), EngineError> {
    let mut buf = [0u8; COPY_BUF_SIZE];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|_| unsafe_archive_err(name))?;
        if n == 0 {
            break;
        }
        writer
            .write_all(&buf[..n])
            .map_err(|_| unpack_fs_err(name, folder))?;
    }
    writer.flush().map_err(|_| unpack_fs_err(name, folder))?;
    Ok(())
}

#[cfg(unix)]
fn apply_unix_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let safe_mode = mode & 0o777;
    if safe_mode != 0 {
        fs::set_permissions(path, fs::Permissions::from_mode(safe_mode))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn apply_unix_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn create_symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn create_symlink(_target: &Path, _link: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "symlinks in archives are not supported on this platform",
    ))
}

/// Unpack a `.zip` or `.tar.gz` archive into `folder`, rejecting path traversal, absolute
/// paths, special device nodes, and links that escape `folder`.
pub fn unpack(archive: &Path, folder: &Path) -> Result<(), EngineError> {
    let name = archive
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("archive");

    fs::create_dir_all(folder).map_err(|_| unpack_fs_err(name, folder))?;
    let canonical_root = fs::canonicalize(folder).map_err(|_| unpack_fs_err(name, folder))?;

    if name.ends_with(".zip") {
        unpack_zip(archive, folder, &canonical_root, name)
    } else {
        unpack_tar_gz(archive, folder, &canonical_root, name)
    }
}

fn unpack_zip(
    archive: &Path,
    folder: &Path,
    canonical_root: &Path,
    name: &str,
) -> Result<(), EngineError> {
    let file = File::open(archive).map_err(|_| unpack_fs_err(name, folder))?;
    let mut bundle = ZipArchive::new(file).map_err(|_| unsafe_archive_err(name))?;

    for idx in 0..bundle.len() {
        let mut entry = bundle.by_index(idx).map_err(|_| unsafe_archive_err(name))?;
        let raw_name = entry
            .name()
            .map_err(|_| unsafe_archive_err(name))?
            .to_string();
        if raw_name.is_empty() || raw_name == "." || raw_name == "./" {
            continue;
        }
        let rel = safe_relative_path(&raw_name).ok_or_else(|| unsafe_archive_err(name))?;
        let dest = canonical_root.join(&rel);

        let unix_mode = entry.unix_mode();
        let is_symlink = unix_mode.is_some_and(|m| (m & 0o170000) == 0o120000);

        if is_symlink {
            let mut target_str = String::new();
            entry
                .read_to_string(&mut target_str)
                .map_err(|_| unsafe_archive_err(name))?;
            let safe_target = validate_symlink_target(&rel, target_str.trim())
                .ok_or_else(|| unsafe_archive_err(name))?;
            ensure_safe_parent(canonical_root, &dest, name, folder)?;
            if dest.symlink_metadata().is_ok() {
                let _ = fs::remove_file(&dest);
            }
            create_symlink(&safe_target, &dest).map_err(|_| unpack_fs_err(name, folder))?;
            continue;
        }

        if entry.is_dir() {
            ensure_safe_parent(canonical_root, &dest, name, folder)?;
            fs::create_dir_all(&dest).map_err(|_| unpack_fs_err(name, folder))?;
            continue;
        }

        ensure_safe_parent(canonical_root, &dest, name, folder)?;
        if let Ok(meta) = dest.symlink_metadata() {
            if meta.file_type().is_symlink() {
                return Err(unsafe_archive_err(name));
            }
        }
        let mut out = File::create(&dest).map_err(|_| unpack_fs_err(name, folder))?;
        copy_entry(&mut entry, &mut out, name, folder)?;
        if let Some(mode) = unix_mode {
            let _ = apply_unix_mode(&dest, mode);
        }
    }
    Ok(())
}

fn unpack_tar_gz(
    archive: &Path,
    folder: &Path,
    canonical_root: &Path,
    name: &str,
) -> Result<(), EngineError> {
    let file = File::open(archive).map_err(|_| unpack_fs_err(name, folder))?;
    let decoder = GzDecoder::new(file);
    let mut bundle = Archive::new(decoder);
    let entries = bundle.entries().map_err(|_| unsafe_archive_err(name))?;

    for item in entries {
        let mut entry = item.map_err(|_| unsafe_archive_err(name))?;
        let raw_path = entry
            .path_bytes()
            .into_owned();
        let raw_str = std::str::from_utf8(&raw_path).map_err(|_| unsafe_archive_err(name))?;
        if raw_str.is_empty() || raw_str == "." || raw_str == "./" {
            continue;
        }
        let rel = safe_relative_path(raw_str).ok_or_else(|| unsafe_archive_err(name))?;
        let dest = canonical_root.join(&rel);
        let entry_type = entry.header().entry_type();

        match entry_type {
            EntryType::Directory => {
                ensure_safe_parent(canonical_root, &dest, name, folder)?;
                fs::create_dir_all(&dest).map_err(|_| unpack_fs_err(name, folder))?;
            }
            EntryType::Regular | EntryType::Continuous => {
                ensure_safe_parent(canonical_root, &dest, name, folder)?;
                if let Ok(meta) = dest.symlink_metadata() {
                    if meta.file_type().is_symlink() {
                        return Err(unsafe_archive_err(name));
                    }
                }
                let mode = entry.header().mode().unwrap_or(0);
                let mut out = File::create(&dest).map_err(|_| unpack_fs_err(name, folder))?;
                copy_entry(&mut entry, &mut out, name, folder)?;
                let _ = apply_unix_mode(&dest, mode);
            }
            EntryType::Symlink => {
                let link_bytes = entry
                    .link_name_bytes()
                    .ok_or_else(|| unsafe_archive_err(name))?;
                let link_str =
                    std::str::from_utf8(&link_bytes).map_err(|_| unsafe_archive_err(name))?;
                let safe_target = validate_symlink_target(&rel, link_str)
                    .ok_or_else(|| unsafe_archive_err(name))?;
                ensure_safe_parent(canonical_root, &dest, name, folder)?;
                if dest.symlink_metadata().is_ok() {
                    let _ = fs::remove_file(&dest);
                }
                create_symlink(&safe_target, &dest).map_err(|_| unpack_fs_err(name, folder))?;
            }
            EntryType::Link => {
                let link_bytes = entry
                    .link_name_bytes()
                    .ok_or_else(|| unsafe_archive_err(name))?;
                let link_str =
                    std::str::from_utf8(&link_bytes).map_err(|_| unsafe_archive_err(name))?;
                let target_rel =
                    safe_relative_path(link_str).ok_or_else(|| unsafe_archive_err(name))?;
                let target_abs = canonical_root.join(&target_rel);
                let canonical_target =
                    fs::canonicalize(&target_abs).map_err(|_| unsafe_archive_err(name))?;
                if !canonical_target.starts_with(canonical_root) {
                    return Err(unsafe_archive_err(name));
                }
                ensure_safe_parent(canonical_root, &dest, name, folder)?;
                if dest.symlink_metadata().is_ok() {
                    let _ = fs::remove_file(&dest);
                }
                fs::hard_link(&canonical_target, &dest)
                    .map_err(|_| unpack_fs_err(name, folder))?;
            }
            EntryType::XGlobalHeader | EntryType::XHeader | EntryType::GNULongName | EntryType::GNULongLink => {
                // Handled internally by `tar`, skip if surfaced.
            }
            _ => {
                return Err(unsafe_archive_err(name));
            }
        }
    }

    // Drain any remaining bytes in the gzip stream to catch truncated trailers.
    let mut decoder = bundle.into_inner();
    let mut tail = [0u8; 64];
    loop {
        match decoder.read(&mut tail) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => return Err(unsafe_archive_err(name)),
        }
    }

    Ok(())
}

/// Return `true` if `name` matches the scratch directory pattern `engine-[a-z0-9_]{8}`.
pub fn is_scratch_name(name: &str) -> bool {
    let Some(suffix) = name.strip_prefix("engine-") else {
        return false;
    };
    suffix.len() == 8
        && suffix
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Remove stale `engine-<8chars>` scratch directories left behind by a killed setup run.
///
/// Regular files, symlinks, and folders with non-matching names are left untouched.
pub fn sweep(data_dir: &Path) {
    let Ok(entries) = fs::read_dir(data_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !is_scratch_name(name) {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() && !ft.is_symlink() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Return `true` when `folder` contains files from another build, missing markers, or a
/// tampered `.installed` marker.
pub fn needs_clear(folder: &Path, assets: &[Asset]) -> bool {
    if !folder.is_dir() {
        return false;
    }
    let Ok(mut entries) = fs::read_dir(folder) else {
        return false;
    };
    let mut has_any = false;
    let mut markers = Vec::new();
    while let Some(Ok(entry)) = entries.next() {
        has_any = true;
        let path = entry.path();
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name.ends_with(".installed") {
                markers.push((name.to_string(), path));
            }
        }
    }
    if !has_any {
        return false;
    }
    if markers.is_empty() {
        return true;
    }
    let pins: HashMap<String, String> = assets
        .iter()
        .map(|a| (format!("{}.installed", a.name), format!("sha256:{}", a.sha256)))
        .collect();
    markers
        .iter()
        .any(|(name, path)| pins.get(name).map(String::as_str) != Some(marker(path).as_str()))
}

/// Return `true` when the primary asset's `.installed` marker is present, but the engine
/// executable itself is missing from `folder`.
pub fn gutted(host: &dyn EngineHost, folder: &Path, assets: &[Asset]) -> bool {
    let Some(first) = assets.first() else {
        return false;
    };
    if !complete(folder, std::slice::from_ref(first)) {
        return false;
    }
    let Some(base_program) = program_for_repo(&first.repo) else {
        return false;
    };
    let exe = if host.system() == System::Windows {
        format!("{base_program}.exe")
    } else {
        base_program.to_string()
    };
    !contains_file_named(folder, &exe)
}

/// Remove an existing engine folder before re-unpacking.
pub fn clear(host: &dyn EngineHost, folder: &Path) -> Result<(), EngineError> {
    host.remove_dir_all(folder).map_err(|_| {
        EngineError::Filesystem(format!(
            "Could not replace the engine in {}; press Stop server, close programs using that folder, and run engine setup again.",
            folder.display()
        ))
    })
}

/// Move `src` into `dst`, retrying briefly on Windows when a file handle is temporarily busy.
pub fn move_into_place(host: &dyn EngineHost, src: &Path, dst: &Path) -> Result<(), EngineError> {
    let retries = if host.system() == System::Windows {
        10
    } else {
        0
    };
    for left in (0..=retries).rev() {
        match host.replace_path(src, dst) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                if left > 0 {
                    host.sleep(Duration::from_millis(300), None);
                }
            }
            Err(_) => break,
        }
    }
    let name = src
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("folder");
    Err(EngineError::Filesystem(format!(
        "Could not move {name} into place; close programs using {} and run engine setup again.",
        dst.display()
    )))
}

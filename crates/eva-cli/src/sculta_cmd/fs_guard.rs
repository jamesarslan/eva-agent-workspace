//! Safe filename, input reading, and staged output publishing for `eva sculta`.
//!
//! Enforces a single safe filename in the current working folder, rejects symlinks,
//! hard links, devices, and traversal, and stages builds privately before publishing.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Maximum accepted `.sculta` source size (512 KiB).
pub(crate) const MAX_INPUT_BYTES: u64 = 512 * 1024;

const MAX_NAME_BYTES: usize = 200;

/// Validated scene filename and its three derived output filenames in the same folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedName {
    pub(crate) input: String,
    pub(crate) stem: String,
    pub(crate) glb: String,
    pub(crate) obj: String,
    pub(crate) png: String,
}

impl ValidatedName {
    /// Validate a single safe `.sculta` filename in the current folder.
    ///
    /// Allows one optional leading `./`, rejects directories, absolute paths, hidden files,
    /// traversal, Windows drives/streams, reserved device names, commas, and control/bidi characters.
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        let name = raw.strip_prefix("./").unwrap_or(raw);
        if name.is_empty() {
            return Err("Give a .sculta file name in this folder, for example: eva sculta build tower.sculta".into());
        }
        if name.len() > MAX_NAME_BYTES {
            return Err("Scene file name is too long.".into());
        }
        if name.trim() != name {
            return Err("Scene file name must not start or end with spaces.".into());
        }
        if name.contains(['/', '\\']) {
            return Err(
                "Use a single .sculta file name in the current folder, without folders or paths."
                    .into(),
            );
        }
        if name.contains(':') {
            return Err(
                "Scene file name must not contain ':' (drive letters or streams are not allowed)."
                    .into(),
            );
        }
        if name.contains([',', ';', '\0']) {
            return Err("Pass one plain .sculta file name at a time.".into());
        }
        if name.chars().any(|c| c.is_control() || is_bidi_char(c)) {
            return Err("Scene file name contains control or formatting characters.".into());
        }
        if name.starts_with('.') {
            return Err("Hidden files and relative traversal names are not allowed.".into());
        }
        if name.starts_with('-') {
            return Err("Scene file name must not start with '-'.".into());
        }
        if name.ends_with('.') {
            return Err("Scene file name must not end with '.'.".into());
        }
        let Some(stem) = name.strip_suffix(".sculta") else {
            return Err("Scene file name must end with .sculta.".into());
        };
        if stem.is_empty() {
            return Err("Scene file name must have a name before .sculta.".into());
        }
        if stem.starts_with(['.', '-']) || stem.ends_with('.') || stem.contains("..") {
            return Err("Scene file name contains an invalid stem.".into());
        }
        let mut chars = stem.chars();
        if !chars.next().is_some_and(|c| c.is_ascii_alphanumeric()) {
            return Err("Scene file name must start with an ASCII letter or digit.".into());
        }
        if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
            return Err(
                "Scene file name may use only ASCII letters, digits, '.', '_' and '-'.".into(),
            );
        }
        if is_reserved_device_name(stem) {
            return Err("Scene file name uses a reserved system device name.".into());
        }
        Ok(Self {
            input: name.to_string(),
            stem: stem.to_string(),
            glb: format!("{stem}.glb"),
            obj: format!("{stem}.obj"),
            png: format!("{stem}.png"),
        })
    }

    pub(crate) fn outputs(&self) -> [&str; 3] {
        [&self.glb, &self.obj, &self.png]
    }
}

fn is_bidi_char(c: char) -> bool {
    matches!(
        c,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}'
    )
}

fn is_reserved_device_name(stem: &str) -> bool {
    let first = stem.split('.').next().unwrap_or(stem);
    is_windows_device(stem) || is_windows_device(first)
}

fn is_windows_device(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$" | "clock$"
    ) {
        return true;
    }
    let rest = lower
        .strip_prefix("com")
        .or_else(|| lower.strip_prefix("lpt"));
    rest.is_some_and(|digits| digits.len() == 1 && digits.as_bytes()[0].is_ascii_digit())
}

/// Verify that `meta` describes a plain regular file with a single link and no symlink/special flags.
pub(crate) fn check_regular_single_link(meta: &fs::Metadata) -> Result<(), &'static str> {
    let kind = meta.file_type();
    if kind.is_symlink() {
        return Err("symbolic links are not allowed");
    }
    if !kind.is_file() {
        return Err("must be a regular file");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err("hard-linked files are not allowed");
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN: u32 = 0x0002;
        const SYSTEM: u32 = 0x0004;
        const DEVICE: u32 = 0x0040;
        const REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & (HIDDEN | SYSTEM | DEVICE | REPARSE_POINT) != 0 {
            return Err("special, hidden, or linked files are not allowed");
        }
    }
    Ok(())
}

/// Safely read a `.sculta` source file from `cwd`, enforcing regular single-link file, size cap, and UTF-8.
pub(crate) fn read_scene_file(cwd: &Path, name: &ValidatedName) -> Result<String, String> {
    let path = cwd.join(&name.input);
    let lmeta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Err(format!(
                "Scene file '{}' was not found in this folder.",
                name.input
            ));
        }
        Err(err) => {
            return Err(format!("Could not inspect '{}': {err}", name.input));
        }
    };
    if let Err(why) = check_regular_single_link(&lmeta) {
        return Err(format!("Refused '{}': {why}.", name.input));
    }
    if lmeta.len() == 0 {
        return Err(format!("Scene file '{}' is empty.", name.input));
    }
    if lmeta.len() > MAX_INPUT_BYTES {
        return Err(format!(
            "Scene file '{}' is larger than {} KiB.",
            name.input,
            MAX_INPUT_BYTES / 1024
        ));
    }

    let file =
        File::open(&path).map_err(|err| format!("Could not open '{}': {err}", name.input))?;
    let fmeta = file
        .metadata()
        .map_err(|err| format!("Could not inspect open file '{}': {err}", name.input))?;
    if let Err(why) = check_regular_single_link(&fmeta) {
        return Err(format!("Refused '{}': {why}.", name.input));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if fmeta.dev() != lmeta.dev() || fmeta.ino() != lmeta.ino() {
            return Err(format!(
                "Refused '{}': file changed while being opened.",
                name.input
            ));
        }
    }

    let mut bytes = Vec::with_capacity((fmeta.len().min(MAX_INPUT_BYTES)) as usize);
    file.take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("Could not read '{}': {err}", name.input))?;
    if bytes.is_empty() {
        return Err(format!("Scene file '{}' is empty.", name.input));
    }
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(format!(
            "Scene file '{}' is larger than {} KiB.",
            name.input,
            MAX_INPUT_BYTES / 1024
        ));
    }
    if bytes.contains(&0) {
        return Err(format!("Scene file '{}' must be UTF-8 text.", name.input));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("Scene file '{}' must be valid UTF-8 text.", name.input))?;
    if text.trim().is_empty() {
        return Err(format!("Scene file '{}' is empty.", name.input));
    }
    Ok(text)
}

/// Pre-check all three output destinations in `cwd`.
///
/// Always refuses symlinks, hard links, and non-regular entries. Without `replace`, also refuses
/// any existing regular file so existing work is preserved.
pub(crate) fn check_outputs(cwd: &Path, name: &ValidatedName, replace: bool) -> Result<(), String> {
    for out in name.outputs() {
        let dest = cwd.join(out);
        match fs::symlink_metadata(&dest) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(format!("Could not check output '{out}': {err}")),
            Ok(meta) => {
                if let Err(why) = check_regular_single_link(&meta) {
                    return Err(format!("Refused output '{out}': {why}."));
                }
                if !replace {
                    return Err(format!(
                        "Output '{out}' already exists in this folder. Pass --replace to overwrite existing regular outputs."
                    ));
                }
            }
        }
    }
    Ok(())
}

// Keep the file open through the transaction. This prevents a different file from
// reusing the file ID while we decide whether it is still ours to remove.
struct FileIdentity {
    _file: File,
    key: (u64, u64),
    len: u64,
    modified: std::time::SystemTime,
}

fn file_key(file: &File) -> io::Result<(u64, u64)> {
    use cap_fs_ext::MetadataExt;
    let meta = cap_std::fs::File::from_std(file.try_clone()?).metadata()?;
    if meta.nlink() != 1 {
        return Err(io::Error::other("hard-linked files are not allowed"));
    }
    Ok((meta.dev(), meta.ino()))
}

fn check_output_file(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    check_regular_single_link(&meta).map_err(io::Error::other)?;
    #[cfg(windows)]
    file_key(&File::open(path)?)?;
    Ok(())
}

impl FileIdentity {
    fn matches(&self, dest: &Path) -> io::Result<bool> {
        check_output_file(dest)?;
        let current = File::open(dest)?;
        let meta = current.metadata()?;
        Ok(meta.len() == self.len
            && meta.modified()? == self.modified
            && self.key == file_key(&current)?)
    }
}

// Create the destination exclusively, including on filesystems without hard links.
// The source in the private directory is still available if the copy fails.
fn place_no_clobber(src: &Path, dest: &Path) -> io::Result<FileIdentity> {
    let mut reader = File::open(src)?;
    let mut file = OpenOptions::new().write(true).create_new(true).open(dest)?;
    if let Err(err) = io::copy(&mut reader, &mut file).and_then(|_| file.flush()) {
        if let (Ok(own), Ok(now)) = (file_key(&file), File::open(dest).and_then(|f| file_key(&f))) {
            if own == now && check_output_file(dest).is_ok() {
                let _ = fs::remove_file(dest);
            }
        }
        return Err(err);
    }
    let meta = file.metadata()?;
    // Record the ID while this path still names our file. An open handle to an
    // unlinked file can later report zero links even on the first rollback.
    Ok(FileIdentity {
        key: file_key(&file)?,
        _file: file,
        len: meta.len(),
        modified: meta.modified()?,
    })
}

fn restore_no_clobber(backup: &Path, dest: &Path) -> io::Result<()> {
    // A hard link preserves the original permissions and times on ordinary disks.
    // Leave the original intact when a new file blocks its path.
    fs::hard_link(backup, dest)?;
    fs::remove_file(backup)
}

trait PublishOps {
    fn place_new(&mut self, src: &Path, dest: &Path) -> io::Result<FileIdentity> {
        place_no_clobber(src, dest)
    }
    fn remove_published(&mut self, dest: &Path) -> io::Result<()> {
        fs::remove_file(dest)
    }
    fn restore_backup(&mut self, backup: &Path, dest: &Path) -> io::Result<()> {
        restore_no_clobber(backup, dest)
    }
}

struct RealPublishOps;
impl PublishOps for RealPublishOps {}

struct Change {
    dest: PathBuf,
    backup: Option<PathBuf>,
    created: Option<FileIdentity>,
}

impl Change {
    fn undo(&self, ops: &mut impl PublishOps) -> io::Result<()> {
        if let Some(file) = &self.created {
            match file.matches(&self.dest) {
                Ok(true) => ops.remove_published(&self.dest)?,
                Ok(false) => {
                    return Err(io::Error::other(
                        "another file now occupies this path and was left untouched",
                    ))
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        if let Some(backup) = &self.backup {
            ops.restore_backup(backup, &self.dest)?;
        }
        Ok(())
    }
}

pub(crate) fn publish_outputs(
    cwd: &Path,
    stage: TempDir,
    name: &ValidatedName,
    replace: bool,
) -> Result<(), String> {
    publish_outputs_with(cwd, stage, name, replace, &mut RealPublishOps)
}

fn publish_outputs_with(
    cwd: &Path,
    stage: TempDir,
    name: &ValidatedName,
    replace: bool,
    ops: &mut impl PublishOps,
) -> Result<(), String> {
    let pairs = [
        ("scene.glb", name.glb.as_str()),
        ("scene.obj", name.obj.as_str()),
        ("scene.png", name.png.as_str()),
    ];
    for (staged, output) in pairs {
        let path = stage.path().join(staged);
        check_output_file(&path)
            .map_err(|why| format!("Refused staged output for '{output}'. {why}"))?;
        if fs::metadata(path).map_or(true, |m| m.len() == 0) {
            return Err(format!("Staged output for '{output}' is empty."));
        }
    }
    check_outputs(cwd, name, replace)?;
    let backups = stage.path().join(".backup");
    if replace {
        fs::create_dir(&backups)
            .map_err(|err| format!("Could not prepare the backup folder. {err}"))?;
    }
    let mut changes = Vec::new();
    let result = pairs.into_iter().try_for_each(|(staged, output)| {
        let dest = cwd.join(output);
        let mut backup = None;
        if replace {
            match check_output_file(&dest) {
                Ok(()) => {
                    let old = backups.join(output);
                    fs::rename(&dest, &old)
                        .map_err(|err| format!("Could not back up '{output}'. {err}"))?;
                    backup = Some(old);
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(format!("Refused output '{output}'. {err}")),
            }
        }
        let action = if backup.is_some() { "replace" } else { "write" };
        // Include the current backup even if writing the very first file fails.
        changes.push(Change {
            dest,
            backup,
            created: None,
        });
        let change = changes.last_mut().expect("pushed above");
        let file = ops
            .place_new(&stage.path().join(staged), &change.dest)
            .map_err(|err| format!("Could not {action} '{output}'. {err}"))?;
        change.created = Some(file);
        Ok(())
    });
    let Err(mut why) = result else { return Ok(()) };
    let mut retain = false;
    for change in changes.iter().rev() {
        if let Err(err) = change.undo(ops) {
            let name = change
                .dest
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            why.push_str(&format!(" Could not undo '{name}'. {err}."));
            retain |= change.backup.is_some();
        }
    }
    if retain {
        let kept = stage.keep().join(".backup");
        why.push_str(&format!(
            " To recover the previous files, check the backups retained in '{}'.",
            kept.display()
        ));
    }
    Err(why)
}

#[cfg(test)]
mod tests;

//! An explicit grant for commands in a disposable project. Never fall back to the host.
use std::io;
use std::path::Path;
use std::process::Command;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub(super) type Scratch = tempfile::TempDir;
#[cfg(not(target_os = "macos"))]
pub(super) type Scratch = ();
type Prepared = (Command, Option<Scratch>);

fn denied(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

pub(crate) fn validate(root: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    let available = linux::available();
    #[cfg(target_os = "macos")]
    let available = macos::available();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let available = false;
    if !available {
        return Err(denied(
            "The command sandbox needs sandbox-exec on macOS or Bubblewrap on Linux.",
        ));
    }
    // Some hosts have Bubblewrap installed but do not allow user namespaces.
    // Discover that before making a paid model request.
    let (mut probe, _scratch) = prepare(root, root, "/usr/bin/true", &[])?;
    if !probe.output()?.status.success() {
        return Err(denied(
            "The command sandbox could not start. No project command ran.",
        ));
    }
    Ok(())
}

fn sensitive(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_lowercase();
    matches!(
        name.as_str(),
        ".git" | ".eva" | ".ssh" | ".aws" | ".gnupg" | ".netrc" | ".npmrc" | ".env"
    ) || name.starts_with(".env.") && name != ".env.example"
}

fn check_tree(root: &Path) -> io::Result<()> {
    // Reject broad grants, links to outside files, and sockets connected to the host.
    let broad = ["HOME", "USERPROFILE", "EVA_HOME"]
        .iter()
        .filter_map(std::env::var_os)
        .map(std::path::PathBuf::from)
        .chain([std::env::temp_dir()])
        .filter_map(|p| p.canonicalize().ok())
        .any(|p| p.starts_with(root));
    let system = [
        "/System",
        "/Library",
        "/Applications",
        "/private/etc",
        "/usr",
        "/etc",
        "/bin",
        "/sbin",
        "/dev",
    ];
    let overlaps = |path: &Path| path.starts_with(root) || root.starts_with(path);
    let data = std::env::var_os("EVA_HOME").and_then(|d| Path::new(&d).canonicalize().ok());
    if data.as_deref().is_some_and(overlaps)
        || system.iter().any(|dir| overlaps(Path::new(dir)))
        || root.components().any(|c| sensitive(c.as_os_str()))
        || broad
        || root.parent().and_then(Path::parent).is_none()
        || root.canonicalize()? != root
    {
        return Err(denied(
            "Choose a disposable project folder, outside Eva's data folder.",
        ));
    }
    let mut dirs = vec![root.to_path_buf()];
    let mut entries = 0;
    while let Some(dir) = dirs.pop() {
        for entry in dir.read_dir()? {
            entries += 1;
            if entries > 100_000 {
                return Err(denied("The command sandbox needs a smaller project copy."));
            }
            let entry = entry?;
            let kind = entry.file_type()?;
            if !kind.is_dir() && !kind.is_file() {
                return Err(denied(
                    "The command sandbox needs a project without links or special files.",
                ));
            }
            #[cfg(unix)]
            if kind.is_file() {
                use std::os::unix::fs::MetadataExt;
                if entry.metadata()?.nlink() != 1 {
                    return Err(denied("Use a project copy without hard links."));
                }
            }
            // The backends mask top-level Git metadata, including a worktree pointer.
            if dir == root && entry.file_name() == ".git" {
                continue;
            }
            if sensitive(&entry.file_name()) {
                return Err(denied(
                    "Use a clean project copy without credentials or nested repositories.",
                ));
            }
            if kind.is_dir() {
                dirs.push(entry.path());
            }
        }
    }
    Ok(())
}

pub(super) fn prepare(
    root: &Path,
    cwd: &Path,
    program: &str,
    args: &[String],
) -> io::Result<Prepared> {
    if program.starts_with('-')
        || program.is_empty()
        || !cwd.starts_with(root)
        || cwd.canonicalize()? != cwd
    {
        return Err(denied(
            "Choose a program and a working folder inside the project.",
        ));
    }
    check_tree(root)?;
    #[cfg(target_os = "linux")]
    {
        linux::prepare(root, cwd, program.as_ref(), args).map(|cmd| (cmd, None))
    }
    #[cfg(target_os = "macos")]
    {
        macos::prepare(root, cwd, program.as_ref(), args)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = args;
        Err(denied("Command sandbox unavailable."))
    }
}

#[cfg(test)]
mod tests;

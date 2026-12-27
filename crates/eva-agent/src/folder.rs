//! What kind of folder a conversation is in.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Project,
    /// The person's own home folder.
    Home,
    /// A disk, a folder of the system, or one that holds the homes of people.
    Broad,
}

/// Folders of the system, with everything in them.
const SYSTEM: [&str; 12] = ["/etc", "/usr", "/bin", "/sbin", "/lib", "/boot", "/dev", "/proc", "/sys", "/System", "/Library", "/Applications"];
/// Folders where only what is in them can be a project.
const HOLDERS: [&str; 10] = ["/home", "/Users", "/Volumes", "/mnt", "/media", "/tmp", "/opt", "/var", "/root", "/srv"];

pub fn kind(folder: &Path) -> Kind {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    kind_for(folder, home.as_deref())
}

fn kind_for(folder: &Path, home: Option<&Path>) -> Kind {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let folder = real(folder);
    if let Some(home) = home.map(real) {
        if folder == home {
            return Kind::Home;
        }
        if home.starts_with(&folder) {
            return Kind::Broad;
        }
    }
    // macOS keeps /etc, /var and /tmp there.
    let folder = folder.strip_prefix("/private").map(|rest| Path::new("/").join(rest)).unwrap_or(folder);
    let is = |path: &&str| folder == Path::new(path);
    let of_volume = folder.parent().is_some_and(|parent| ["/Volumes", "/mnt", "/media"].iter().any(|holder| parent == Path::new(holder)));
    let system = SYSTEM.iter().any(|path| folder.starts_with(path)) || windows_system(&folder);
    if folder.parent().is_none() || HOLDERS.iter().any(|path| is(&path)) || of_volume || system {
        Kind::Broad
    } else {
        Kind::Project
    }
}

fn windows_system(folder: &Path) -> bool {
    let path = folder.to_string_lossy().trim_start_matches(r"\\?\").to_lowercase();
    let after = path.get(1..).and_then(|rest| rest.strip_prefix(r":\")).unwrap_or("");
    ["windows", "program files", "program files (x86)", "programdata"].iter().any(|name| after == *name || after.strip_prefix(name).is_some_and(|rest| rest.starts_with('\\')))
        || after == "users"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_home_folder_a_disk_and_the_system_are_no_projects() {
        let home = tempfile::tempdir().unwrap();
        let repo = home.path().join("demo-repo");
        std::fs::create_dir(&repo).unwrap();
        let of = |path: &Path| kind_for(path, Some(home.path()));
        assert_eq!((of(home.path()), of(&repo), of(home.path().parent().unwrap())), (Kind::Home, Kind::Project, Kind::Broad));
        for path in ["/", "/etc", "/usr/share", "/Volumes/Disk", "/mnt/data", "/home", r"C:\Windows\System32", r"\\?\C:\Program Files"] {
            assert_eq!(of(Path::new(path)), Kind::Broad, "{path}");
        }
        assert_eq!(of(Path::new("/Volumes/Disk/demo-repo")), Kind::Project);
        #[cfg(unix)]
        {
            let link = home.path().join("link");
            std::os::unix::fs::symlink(home.path(), &link).unwrap();
            assert_eq!(of(&link), Kind::Home, "a link to it is the same folder");
        }
    }
}

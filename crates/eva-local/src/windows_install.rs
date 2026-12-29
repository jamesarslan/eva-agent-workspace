//! Identify the workspace installation even during a repair, when Setup can
//! have removed the bundle marker without finishing its uninstaller.
use std::path::Path;

pub fn workspace_folder(dir: &Path) -> bool {
    let local = std::env::var_os("LOCALAPPDATA");
    recognize(dir, local.as_deref().map(Path::new))
}

fn recognize(dir: &Path, local: Option<&Path>) -> bool {
    if !dir.join("eva-d.exe").is_file() || !dir.join("eva-tray.exe").is_file() {
        return false;
    }
    let same = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
    if local.is_some_and(|p| p.is_absolute() && same(&p.join("Programs/Eva")) == same(dir)) {
        return true;
    }
    // Inno Setup advances the number if another uninstaller already exists.
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            name.strip_prefix("unins")
                .and_then(|s| s.strip_suffix(".exe"))
                .is_some_and(|n| n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit()))
                && entry.path().is_file()
                && entry.path().with_extension("dat").is_file()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn windows_setup_can_recognize_an_interrupted_upgrade() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let local = std::env::temp_dir().join(format!("eva-install-test-{}-{stamp}", std::process::id()));
        let dir = local.join("Programs/Eva");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("eva.exe"), b"").unwrap();
        assert!(!recognize(&dir, Some(&local)));
        for name in ["eva-d.exe", "eva-tray.exe"] {
            fs::write(dir.join(name), b"").unwrap();
        }
        assert!(recognize(&dir, Some(&local)));
        assert!(!recognize(&dir, None));
        fs::write(dir.join("unins001.exe"), b"").unwrap();
        fs::write(dir.join("unins001.dat"), b"").unwrap();
        assert!(recognize(&dir, None));
        fs::remove_dir_all(local).unwrap();
    }
}

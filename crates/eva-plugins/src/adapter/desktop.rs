//! Pinned DeepSeek Computer Use sidecar for the local owner. This is deliberately
//! outside the account store. No harness or account grant can select the server.
use super::{install, Error, Package};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

pub(super) const PIN: &str = "@deepseek-ai/dsh@0.3.0-rc.2";
pub const VERSION: &str = "0.3.0-rc.2";
const PACKAGE: Package = Package {
    pin: PIN,
    lock: include_str!("../../assets/adapters/dsh.lock.json"),
    cli: "node_modules/@deepseek-ai/dsh/lib/bin.js",
};

pub const SUPPORTED: bool = cfg!(any(
    all(
        target_os = "macos",
        any(target_arch = "aarch64", target_arch = "x86_64")
    ),
    all(windows, target_arch = "x86_64"),
));

#[derive(Serialize)]
pub struct Setup {
    pub platform: &'static str,
    pub version: &'static str,
    pub installed: bool,
    pub damaged: bool,
    pub node: bool,
    pub npm: bool,
}

pub fn setup(home: &Path) -> Setup {
    let installed = SUPPORTED && PACKAGE.installed(home).is_some();
    Setup {
        platform: if SUPPORTED {
            std::env::consts::OS
        } else {
            "unsupported"
        },
        version: VERSION,
        installed,
        damaged: SUPPORTED && !installed && PACKAGE.folder(home).join("active").is_file(),
        node: SUPPORTED && install::program("node").is_ok(),
        npm: SUPPORTED && install::npm_available(),
    }
}

pub fn install(home: &Path, repair: bool) -> Result<(), Error> {
    if !SUPPORTED {
        return Err(Error::validation(
            "Computer Use needs macOS 14 or later or x64 Windows.",
        ));
    }
    install::publish(&PACKAGE, home, &install::System, repair, || Ok(()))
}

/// Retire the private install. Leave unrelated folders and system permissions alone.
pub fn remove(home: &Path) -> Result<(), Error> {
    let root = PACKAGE.folder(home);
    let blocked = || Error::validation("Close Computer Use and check access to Eva’s data folder.");
    if !SUPPORTED
        || !home
            .join("plugin-adapters")
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir())
        || !root.symlink_metadata().is_ok_and(|m| m.is_dir())
    {
        return Err(blocked());
    }
    let lock = fs::OpenOptions::new()
        .write(true)
        .open(root.join("install.lock"))
        .map_err(|_| blocked())?;
    let _lease = install::lock_adapter(lock).map_err(|_| blocked())?;
    let active = Package::active_id(&root).ok_or_else(blocked)?;
    let dir = root.join(active);
    install::prune(&root, "", None);
    if dir.symlink_metadata().is_ok() {
        return Err(blocked());
    }
    fs::remove_file(root.join("active")).map_err(|_| blocked())
}

/// Return just the private entry point and the system's Node interpreter. Never
/// load a user's DSH installation, shell shim or fallback from a project.
pub fn program(home: &Path) -> Option<(PathBuf, PathBuf)> {
    if !SUPPORTED {
        return None;
    }
    Some((install::program("node").ok()?, PACKAGE.installed(home)?))
}

// npm ci checks every archive. Also catch damaged launches or a missing native
// helper before running Node. Digests are from the pinned platform archives.
pub(super) fn intact(dir: &Path) -> bool {
    let (native, hash) = if cfg!(windows) {
        (
            "dsh-cua-windows/native/bin/win-x64/dsh-cua-windows.exe",
            "88ec116ee1d9a4d8690d9acc09cd06139d38810412daafa489598313398836c1",
        )
    } else if cfg!(target_arch = "aarch64") {
        ("dsh-cua-macos/native/bin/darwin-arm64/34d73eda7a98f952774fa4a1c46c315eb54947406dd00122bf3f1b14b4c13792/DSH Computer Use.app/Contents/MacOS/dsh-cua-native", "1bb7719dc9fdc7c0a7bc2047630cdd179a118467e01e2953df23e6c1dd4aa315")
    } else {
        ("dsh-cua-macos/native/bin/darwin-x64/a79fd05a91c980c6230e222e8176ee43ebb566954615850d18c37b658fa56411/DSH Computer Use.app/Contents/MacOS/dsh-cua-native", "508fa50ba2db022fd45e0fbb6daa6d3f53647171af24a8cd14df8254b9b505cf")
    };
    [
        ("dsh/lib/bin.js", "d35e3bd512c438ff509e4b0d0a39fc63d07076d340ea9d6a2a848c3a7c7e74ce"),
        ("dsh-cua-mcp/lib/index.js", "dcf787a588a13620261f40de5a0e2280a917f812fac76678bb5e3294f4ba4a8e"),
        ("dsh-cua/lib/index.js", "ccf867252dc48a05be67e92b2f670a8dc75fe90d5168391d62d18ebbf9478172"),
        (native, hash),
    ].into_iter().all(|(file, expected)| {
        let path = dir.join("node_modules/@deepseek-ai").join(file);
        if !path.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() <= 4_000_000)
            || !matches!((dir.canonicalize(), path.canonicalize()), (Ok(d), Ok(p)) if p.starts_with(&d))
        { return false; }
        #[cfg(unix)]
        if file == native {
            use std::os::unix::fs::PermissionsExt;
            if !path.metadata().is_ok_and(|m| m.permissions().mode() & 0o122 == 0o100) {
                return false;
            }
        }
        fs::read(path).is_ok_and(|b| format!("{:x}", Sha256::digest(b)) == expected)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_release_lock_only_uses_the_official_registry_and_pinned_providers() {
        let lock: serde_json::Value = serde_json::from_str(PACKAGE.lock).unwrap();
        let packages = lock["packages"].as_object().unwrap();
        assert_eq!(packages[""]["dependencies"]["@deepseek-ai/dsh"], VERSION);
        assert!(packages.len() > 5);
        for (dir, data) in packages.iter().filter(|(k, _)| !k.is_empty()) {
            assert!(data["resolved"]
                .as_str()
                .unwrap()
                .starts_with("https://registry.npmjs.org/"));
            assert!(data["integrity"].as_str().unwrap().starts_with("sha512-"));
            assert!(data["license"].is_string());
            if dir.starts_with("node_modules/@deepseek-ai/dsh") {
                assert_eq!(data["version"], VERSION);
            }
        }
        for name in [
            "dsh",
            "dsh-cua",
            "dsh-cua-mcp",
            "dsh-cua-macos",
            "dsh-cua-windows",
        ] {
            assert_eq!(
                packages[&format!("node_modules/@deepseek-ai/{name}")]["license"],
                "MIT"
            );
        }
    }

    #[test]
    fn desktop_remove_retires_only_eva_marked_generations() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let root = PACKAGE.folder(home);
        let generation = "0000000000000001";
        let unrelated = root.join("0000000000000002");
        fs::create_dir_all(root.join(generation)).unwrap();
        fs::create_dir(&unrelated).unwrap();
        fs::write(unrelated.join("notes"), "keep").unwrap();
        fs::write(root.join("active"), generation).unwrap();
        fs::write(root.join("install.lock"), "").unwrap();
        // An arbitrary local folder is never eligible for removal.
        assert!(remove(home).is_err());
        assert!(root.join(generation).is_dir());
        fs::write(root.join(generation).join(".eva-adapter"), generation).unwrap();
        assert_eq!(remove(home).is_ok(), SUPPORTED);
        assert_eq!(root.join(generation).exists(), !SUPPORTED);
        assert_eq!(root.join("active").exists(), !SUPPORTED);
        assert_eq!(fs::read_to_string(unrelated.join("notes")).unwrap(), "keep");
    }

    #[test]
    fn desktop_program_requires_its_own_complete_install_and_status_is_passive() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        assert!(!setup(home).installed && !setup(home).damaged);
        assert!(program(home).is_none());
        assert_eq!(home.read_dir().unwrap().count(), 0);
        let root = PACKAGE.folder(home);
        let bin = root.join("0123456789abcdef").join(PACKAGE.cli);
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(root.join("active"), "0123456789abcdef").unwrap();
        fs::write(bin, "do not execute").unwrap();
        assert!(!setup(home).installed);
        assert_eq!(setup(home).damaged, SUPPORTED);
        assert!(program(home).is_none());
        if !SUPPORTED {
            assert!(install(home, false).is_err());
        }
    }
}

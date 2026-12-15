//! Read-only release guides for the computer running Eva. Assets are opened
//! by the user in a separate tab. Detection never starts or signs in an agent.
use crate::route::BinEnv;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSetup {
    os: String,
    arch: String,
    omp: Option<Release>,
    pi: Option<Release>,
    omp_override: bool,
    pi_override: bool,
    omp_shared: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Release {
    version: String,
    name: String,
    url: String,
    bytes: u64,
    sha256: String,
}

pub(super) fn detect(env: &BinEnv) -> AgentSetup {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let musl = cfg!(target_env = "musl");
    let configured = |key| env.overrides.get(key).is_some_and(|s| !s.trim().is_empty());
    AgentSetup {
        os: os.into(),
        arch: arch.into(),
        omp: release("omp", os, arch, musl),
        pi: release("pi", os, arch, musl),
        omp_override: configured("WB_OMP_BIN"),
        pi_override: configured("WB_PI_BIN"),
        omp_shared: crate::model_connections::omp::resolve_bin(env, None).is_ok(),
    }
}

fn release(id: &str, os: &str, arch: &str, musl: bool) -> Option<Release> {
    let (project, version) = match id {
        "omp" => ("can1357/oh-my-pi", "19.6.1"),
        "pi" => ("earendil-works/pi", "1.10.0"),
        _ => return None,
    };
    let platform = match os {
        "macos" => "darwin",
        "windows" => "windows",
        "linux" if musl && id == "omp" => "linux-musl",
        "linux" if !musl => "linux",
        _ => return None,
    };
    let cpu = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let extension = match (id, os) {
        ("omp", "windows") => ".exe",
        ("pi", "windows") => ".zip",
        ("pi", _) => ".tar.gz",
        _ => "",
    };
    let name = format!("{id}-{platform}-{cpu}{extension}");
    // Match release metadata and the upstream SHA256SUMS.txt (OMP) or
    // SHA256SUMS (Pi) before updating any filename, version, byte count or hash.
    let (bytes, hash) = match name.as_str() {
        "omp-darwin-arm64" => (302_610_736, "3c29857a594fd5ebbc56520ca95e6d3ee6f2265733b3d557706e7f19e047a190"),
        "omp-darwin-x64" => (316_074_656, "208a6abe1962e86157afaf136c40056ae4053bbe8b7231c316eee1552c3c6f3e"),
        "omp-linux-arm64" => (323_668_984, "c0c5c4c24bbfb9134e600f4514e52ed91bd5e86d2f45cb225aeac5272dc544a7"),
        "omp-linux-musl-arm64" => (315_890_904, "b77a5c04d648ad27c3a1f2d04750aaccb1704f2549307f2f16a44d31cdfbedce"),
        "omp-linux-musl-x64" => (320_091_672, "3c6c62dfb4f0006655cf2554e6cdc9cd9b8c71bf2960dc6b18a244601196543e"),
        "omp-linux-x64" => (326_432_944, "ce184ced5af38482d20be7ae5dabe8080ef175e30c1befe7cd6667887bd255a3"),
        "omp-windows-arm64.exe" => (313_592_064, "fa4025d3dc478eef6000906596f3e241d8f447aff529a19ab16cbb5d585b2f3c"),
        "omp-windows-x64.exe" => (331_378_944, "1404178962e67a778da5cbb4d83a4cae92e1e5cd56214caac8cd853fc1435107"),
        "pi-darwin-arm64.tar.gz" => (48_220_918, "f62b267c3f5a47b5cf2c560f883b599f530be1729e5a33b4df4769e9b32b1f8f"),
        "pi-darwin-x64.tar.gz" => (50_728_611, "ef00212bb6347f81c9c0ab1fde4d07ba958ffb26078e07e6c6202ab1907fe4e6"),
        "pi-linux-arm64.tar.gz" => (58_927_410, "8a481b3a167f8442813e2263b1f6025a99480ac39b1d02f841b4627a8b2aaaba"),
        "pi-linux-x64.tar.gz" => (59_061_180, "9d3ab63c88f9974b74526b206592f50b2ef6e5858a5016d174a0234b28a6bd82"),
        "pi-windows-arm64.zip" => (56_756_807, "28cd1c08118f53f643067af6f10b035cfa23138613da4356f67543400ed6f527"),
        "pi-windows-x64.zip" => (62_081_072, "ebfb395df6253aebf410f1efb27c8bc763d126b525f6a6b0adef6b952e5761cb"),
        _ => return None,
    };
    Some(Release {
        url: format!("https://github.com/{project}/releases/download/v{version}/{name}"),
        version: version.into(),
        name,
        bytes,
        sha256: hash.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn recheck_requires_executables_and_never_invokes_agents_or_exposes_override_paths() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join("invoked");
        let mut env = BinEnv {
            home: Some(root.path().to_path_buf()),
            ..BinEnv::default()
        };
        for (name, dir) in [("pi", ".pi/agent/bin"), ("omp", ".local/bin")] {
            let file = root.path().join(dir).join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            let ready = |env: &BinEnv| {
                let path = super::super::resolve_cli_bin(env, name);
                let usable = if name == "omp" {
                    detect(env).omp_shared
                } else {
                    crate::model_connections::pi::checked_bin(env, path.clone()).is_ok()
                };
                assert_eq!(usable, path.is_some());
                usable
            };
            assert!(!ready(&env));
            fs::write(&file, format!("#!/bin/sh\necho ran > '{}'", marker.display())).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(!ready(&env));
            fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(ready(&env));
            let key = format!("WB_{}_BIN", name.to_ascii_uppercase());
            env.overrides.insert(key, file.display().to_string());
            assert!(ready(&env));
            let wire = serde_json::to_string(&detect(&env)).unwrap();
            assert!(!wire.contains(&root.path().display().to_string()));
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(!ready(&env));
            fs::remove_file(file).unwrap();
            assert!(!ready(&env));
            assert!(!marker.exists());
        }
    }

    #[test]
    fn guides_pin_the_hosts_release_or_omit_unsupported_downloads() {
        for id in ["omp", "pi"] {
            for os in ["linux", "macos", "windows"] {
                for arch in ["x86_64", "aarch64"] {
                    let file = release(id, os, arch, false).unwrap();
                    assert!(file.name.starts_with(id));
                    assert!(file.name.contains(if arch == "x86_64" { "x64" } else { "arm64" }));
                    assert!(file.url.ends_with(&format!("/v{}/{}", file.version, file.name)));
                    assert!(file.sha256.len() == 64 && file.sha256.bytes().all(|c| c.is_ascii_hexdigit()));
                    assert!(file.bytes > 1_000_000);
                    if os == "windows" {
                        assert!(file.name.ends_with(if id == "omp" { ".exe" } else { ".zip" }));
                    }
                }
            }
            assert!(release(id, "linux", "x86", false).is_none());
            assert!(release(id, "other", "x86_64", false).is_none());
        }
        let pi = release("pi", "linux", "x86_64", false).unwrap();
        assert_eq!(pi.version, "1.10.0");
        assert_eq!(pi.name, "pi-linux-x64.tar.gz");
        assert_eq!(pi.bytes, 59_061_180);
        assert!(release("pi", "linux", "x86_64", true).is_none());
        assert_eq!(release("omp", "linux", "aarch64", true).unwrap().name, "omp-linux-musl-arm64");
    }
}

//! Setup runs independently so this process releases eva.exe before replacement.
use super::{parse_semver, ReleaseMeta, UpdateHost, DEFAULT_RELEASE_URL};
use ring::digest::{Context, SHA256};
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

pub(super) fn managed(dir: &Path, mode: &str) -> bool {
    #[cfg(windows)]
    {
        matches!(mode, "installer" | "bundle") && eva_local::windows_install::workspace_folder(dir)
    }
    #[cfg(not(windows))]
    {
        let _ = (dir, mode);
        false
    }
}

pub(super) trait Setup {
    fn launch(&self, dir: &Path, url: &str, digest: &str, size: u64) -> Result<(), String>;
}

pub(super) fn update(host: &dyn UpdateHost, dir: &Path, current: &str, setup: &dyn Setup) -> Result<String, String> {
    let release = host.fetch_latest_release(&DEFAULT_RELEASE_URL)?;
    let tag = &release.tag_name;
    let invalid = "GitHub did not return a numbered public release. Nothing was installed.";
    let version = parse_semver(tag).ok_or(invalid)?;
    if release.draft || release.prerelease || *tag != format!("v{}.{}.{}", version.0, version.1, version.2) {
        return Err(invalid.into());
    }
    if version <= parse_semver(current).ok_or("Cannot compare the installed version.")? {
        return Ok(format!("Eva {current} is up to date."));
    }
    let file = format!("Eva-{}-windows-x86_64-setup.exe", &tag[1..]);
    let (digest, size) = checksum(&release, &file)?;
    // Neither a mirror nor a URL in the metadata may select the program we run.
    let repo = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/').trim_end_matches(".git");
    let url = format!("{repo}/releases/download/{tag}/{file}");
    super::out_line(&format!("Downloading and verifying Eva {tag}...")).map_err(|e| e.to_string())?;
    setup.launch(dir, &url, digest, size)?;
    Ok(format!("Started Setup for Eva {tag}. Wait for it to finish, then run eva --version."))
}

fn checksum<'a>(release: &'a ReleaseMeta, file: &str) -> Result<(&'a str, u64), String> {
    let mut assets = release.assets.iter().filter(|a| a.name == file);
    let asset = assets.next().ok_or("This release has no Windows installer yet. Try again later.")?;
    let hash = asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).unwrap_or_default();
    if assets.next().is_some()
        || !(1..=512 * 1024 * 1024).contains(&asset.size)
        || hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("Cannot verify the Windows installer from GitHub. Nothing was installed.".into());
    }
    Ok((hash, asset.size))
}

fn verify(input: impl Read, hash: &str, size: u64) -> Result<(), String> {
    let mut ctx = Context::new(&SHA256);
    let mut total = 0;
    let mut input = input.take(size + 1);
    let mut buf = [0; 65536];
    loop {
        let n = input.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
        total += n as u64;
    }
    let actual: String = ctx.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect();
    if size != total || !actual.eq_ignore_ascii_case(hash) {
        return Err("The Windows installer did not match its published size and SHA-256. Nothing was installed.".into());
    }
    Ok(())
}

pub(super) struct SystemSetup;

impl Setup for SystemSetup {
    fn launch(&self, dir: &Path, url: &str, digest: &str, size: u64) -> Result<(), String> {
        let base = std::env::var_os("LOCALAPPDATA").ok_or("Cannot find your local application folder.")?;
        let cache = Path::new(&base).join("Eva/Updates");
        if !cache.is_absolute() {
            return Err("Cannot find your local application folder.".into());
        }
        let download = || -> io::Result<_> {
            std::fs::create_dir_all(&cache)?;
            let mut temp = tempfile::NamedTempFile::new_in(&cache)?;
            let response = ureq::AgentBuilder::new()
                .https_only(true)
                .timeout(Duration::from_secs(300))
                .build()
                .get(url)
                .call()
                .map_err(io::Error::other)?;
            io::copy(&mut response.into_reader().take(size + 1), &mut temp)?;
            temp.flush()?;
            Ok(temp.into_temp_path())
        };
        let temp = download().map_err(|e| format!("Could not download Eva Setup: {e}"))?;
        verify(std::fs::File::open(&temp).map_err(|e| e.to_string())?, digest, size)?;
        let path = cache.join("EvaSetup.exe");
        temp.persist(&path)
            .map_err(|e| format!("Could not save Eva Setup. Close any previous Setup and retry. {e}"))?;
        let mut read = std::fs::OpenOptions::new();
        read.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            read.share_mode(1); // FILE_SHARE_READ. Block changes through launch.
        }
        let mut file = read.open(&path).map_err(|e| e.to_string())?;
        verify(&mut file, digest, size)?;
        let target = dir.to_str().ok_or("Cannot pass the installation folder to Setup.")?;
        let target = target.strip_prefix(r"\\?\").unwrap_or(target);
        std::process::Command::new(path)
            .current_dir(cache)
            .args(["/SILENT", "/NORESTART"])
            .arg(format!("/DIR={target}"))
            .spawn()
            .map_err(|e| format!("Could not start Eva Setup: {e}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::Asset;
    use super::*;
    use std::{cell::RefCell, path::PathBuf};

    #[derive(Default)]
    struct Fake {
        release: Option<ReleaseMeta>,
        launches: RefCell<Vec<String>>,
    }

    impl UpdateHost for Fake {
        fn current_exe(&self) -> Option<PathBuf> {
            None
        }
        fn platform(&self) -> String {
            "windows-x86_64".into()
        }
        fn is_windows(&self) -> bool {
            true
        }
        fn fetch_latest_release(&self, url: &str) -> Result<ReleaseMeta, String> {
            assert_eq!(url, DEFAULT_RELEASE_URL.as_str());
            self.release.clone().ok_or("offline".into())
        }
    }

    impl Setup for Fake {
        fn launch(&self, dir: &Path, url: &str, digest: &str, size: u64) -> Result<(), String> {
            assert_eq!(dir, Path::new("demo install"));
            assert_eq!(size, 3);
            assert_eq!(digest, "a".repeat(64));
            self.launches.borrow_mut().push(url.to_owned());
            Ok(())
        }
    }

    fn release() -> ReleaseMeta {
        ReleaseMeta {
            tag_name: "v1.2.3".into(),
            html_url: Some("https://example.com/elsewhere".into()),
            assets: vec![Asset {
                name: "Eva-1.2.3-windows-x86_64-setup.exe".into(),
                size: 3,
                digest: Some(format!("sha256:{}", "a".repeat(64))),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn only_a_newer_public_windows_setup_can_start() {
        let dir = Path::new("demo install");
        let mut host = Fake::default();
        assert!(update(&host, dir, "1.2.2", &host).is_err());
        for tag in ["v2.0.0-beta", "1.2.3", "v1.2.3/../other", "v01.2.3"] {
            host.release = Some(ReleaseMeta { tag_name: tag.into(), ..release() });
            assert!(update(&host, dir, "1.2.2", &host).is_err());
        }
        let mut bad = release();
        bad.assets[0].digest = None;
        for invalid in [
            bad,
            ReleaseMeta { draft: true, ..release() },
            ReleaseMeta { prerelease: true, ..release() },
            ReleaseMeta { assets: vec![], ..release() },
        ] {
            host.release = Some(invalid);
            assert!(update(&host, dir, "1.2.2", &host).is_err());
        }
        host.release = Some(release());
        for current in ["1.2.3", "1.2.4"] {
            assert!(update(&host, dir, current, &host).unwrap().contains("up to date"));
        }
        assert!(host.launches.borrow().is_empty());
        assert!(update(&host, dir, "1.2.2", &host).unwrap().contains("Started Setup"));
        assert_eq!(
            *host.launches.borrow(),
            [format!("{}/releases/download/v1.2.3/Eva-1.2.3-windows-x86_64-setup.exe", env!("CARGO_PKG_REPOSITORY"))]
        );
    }

    #[test]
    fn changed_and_truncated_installers_fail_verification() {
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify(&b"abc"[..], hash, 3).is_ok());
        for bytes in ["abd", "ab", "abcd"] {
            assert!(verify(bytes.as_bytes(), hash, 3).is_err());
        }
        assert!(verify(&b"abc"[..], hash, 4).is_err());
    }
}

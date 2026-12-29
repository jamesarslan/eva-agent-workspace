//! Inspect releases or hand a verified Windows workspace update to Setup.
#[cfg(feature = "full")]
mod windows;

use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::LazyLock;
use std::time::Duration;

use clap::Args;
use serde::{Deserialize, Serialize};

use crate::{emit_error, out_line, print_json, Style};

/// Build the GitHub Releases API URL from `CARGO_PKG_REPOSITORY`
/// (`https://github.com/OWNER/NAME` -> `https://api.github.com/repos/OWNER/NAME/releases/latest`).
pub(crate) fn release_url_for_repo(repo: &str) -> String {
    let trimmed = repo.trim().trim_end_matches('/').trim_end_matches(".git");
    if let Some(slug) = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))
    {
        if !slug.is_empty() {
            return format!("https://api.github.com/repos/{slug}/releases/latest");
        }
    }
    String::new()
}

pub(crate) static DEFAULT_RELEASE_URL: LazyLock<String> =
    LazyLock::new(|| release_url_for_repo(env!("CARGO_PKG_REPOSITORY")));
#[cfg(feature = "full")]
const INSTALLED_FILES_MARKER: &str = ".eva-installed-files";
#[cfg(not(feature = "full"))]
/// The install scripts of the agent put it beside the program.
const INSTALLED_FILES_MARKER: &str = "THIRD-PARTY-NOTICES.txt";
const CHECK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Args)]
pub(crate) struct UpdateArgs {
    /// Check the GitHub Releases API for a newer version (HTTPS only, 5-second timeout).
    #[arg(long)]
    pub(crate) check: bool,

    /// Override the HTTPS release metadata URL used with --check.
    #[arg(long, value_name = "URL", requires = "check")]
    pub(crate) source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Asset {
    #[serde(default)]
    name: String,
    digest: Option<String>,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ReleaseMeta {
    #[serde(default)]
    assets: Vec<Asset>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    pub(crate) tag_name: String,
    #[serde(default)]
    pub(crate) html_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UpdateOutput {
    pub(crate) current_version: String,
    pub(crate) platform: String,
    pub(crate) install_mode: String,
    pub(crate) checked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) latest_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) release_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) update_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) check_error: Option<String>,
    pub(crate) upgrade_command: String,
    pub(crate) rollback_note: String,
}

/// Host abstraction for release checks and executable path inspection.
pub(crate) trait UpdateHost {
    fn current_exe(&self) -> Option<PathBuf>;
    fn platform(&self) -> String;
    fn is_windows(&self) -> bool;
    fn fetch_latest_release(&self, url: &str) -> Result<ReleaseMeta, String>;
}

pub(crate) struct SystemUpdateHost;

impl UpdateHost for SystemUpdateHost {
    fn current_exe(&self) -> Option<PathBuf> {
        // On a Mac this is the link in ~/.local/bin, and the files of the installation lie beside the
        // program itself.
        std::env::current_exe().ok().map(|exe| exe.canonicalize().unwrap_or(exe))
    }

    fn platform(&self) -> String {
        format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
    }

    fn is_windows(&self) -> bool {
        cfg!(windows)
    }

    fn fetch_latest_release(&self, url: &str) -> Result<ReleaseMeta, String> {
        validate_source_url(url)?;
        let agent = ureq::AgentBuilder::new().https_only(true).timeout(CHECK_TIMEOUT).build();
        let resp = agent
            .get(url)
            .set(
                "User-Agent",
                &format!("eva/{}", env!("CARGO_PKG_VERSION")),
            )
            .set("Accept", "application/vnd.github+json")
            .call()
            .map_err(|err| format_fetch_error(url, err))?;

        let meta: ReleaseMeta = resp
            .into_json()
            .map_err(|err| format!("Could not read release metadata from {url}: {err}"))?;
        let tag = meta.tag_name.trim().to_string();
        if tag.is_empty() {
            return Err(format!(
                "Release metadata from {url} did not include a version tag."
            ));
        }
        Ok(ReleaseMeta {
            tag_name: tag,
            html_url: meta.html_url.filter(|u| !u.trim().is_empty()),
            ..meta
        })
    }
}

fn format_fetch_error(url: &str, err: ureq::Error) -> String {
    match err {
        ureq::Error::Status(code, _) => {
            format!("Release check returned HTTP {code} from {url}.")
        }
        ureq::Error::Transport(t) => {
            format!("Could not reach {url} (offline or timed out after 5s): {t}")
        }
    }
}

/// Enforce strict HTTPS on the release metadata URL.
pub(crate) fn validate_source_url(url: &str) -> Result<&str, String> {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://") {
        return Err(
            "Update source URL must use https:// (refusing insecure or local scheme).".to_string(),
        );
    }
    let rest = &trimmed["https://".len()..];
    if rest.is_empty() || rest.starts_with('/') || trimmed.chars().any(char::is_whitespace) {
        return Err(format!("Update source URL is not valid: {trimmed}"));
    }
    Ok(trimmed)
}

/// Inno Setup puts this beside the programs it installed.
const UNINSTALLER: &str = "unins000.exe";

/// Detect whether Eva came with the Windows installer, a Linux package or a release bundle, was
/// built from source, or was installed via cargo.
pub(crate) fn detect_install_mode(exe_path: Option<&Path>) -> &'static str {
    let Some(exe) = exe_path else {
        return "cargo";
    };
    if let Some(dir) = exe.parent() {
        if dir.join(UNINSTALLER).is_file() {
            return "installer";
        }
        #[cfg(windows)]
        #[cfg(feature = "full")]
        if eva_local::windows_install::workspace_folder(dir) && !dir.join(INSTALLED_FILES_MARKER).is_file() {
            return "installer";
        }
        if dir == Path::new("/usr/bin") {
            return "package";
        }
        if dir.join(INSTALLED_FILES_MARKER).is_file() {
            return "bundle";
        }
    }
    let lowered = exe.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    if lowered.contains("/target/debug/") || lowered.contains("/target/release/") {
        "source"
    } else {
        "cargo"
    }
}

fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Compare two version strings (with or without leading `v`).
/// Returns `true` when `latest` is strictly newer than `current`.
pub(crate) fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => {
            let cur = current.trim().trim_start_matches(['v', 'V']);
            let lat = latest.trim().trim_start_matches(['v', 'V']);
            !lat.is_empty() && lat != cur
        }
    }
}

#[cfg(feature = "full")]
fn upgrade_instructions(is_windows: bool, install_mode: &str) -> (String, String) {
    let rollback_note = if install_mode == "installer" {
        "Run the setup file of the older version.".to_string()
    } else if install_mode == "package" {
        "Install the package of the older version.".to_string()
    } else if is_windows {
        "install.ps1 keeps *.previous backups next to each binary for instant rollback.".to_string()
    } else {
        "install.sh keeps *.previous backups next to each binary for instant rollback.".to_string()
    };

    let upgrade_command = match (is_windows, install_mode) {
        (_, "installer") => {
            "Run eva update, or download Eva-<version>-windows-x86_64-setup.exe from the release page.".to_string()
        }
        (_, "package") => {
            "Download the .deb or .rpm from the release page, install it with your package manager (sudo apt install ./eva_<version>_amd64.deb or sudo dnf install ./eva-<version>-1.x86_64.rpm), then run eva service restart".to_string()
        }
        (true, "bundle") => {
            "Download the release zip and SHA256SUMS, verify with Get-FileHash -Algorithm SHA256, unpack, then run .\\install.ps1".to_string()
        }
        (false, "bundle") => {
            "Download the release archive and SHA256SUMS, verify with sha256sum -c SHA256SUMS, unpack, then run ./install.sh".to_string()
        }
        (true, _) => {
            "Download the verified Windows release bundle (check SHA256SUMS with Get-FileHash -Algorithm SHA256) and run .\\install.ps1, or rebuild with cargo build --release --locked".to_string()
        }
        (false, _) => {
            "Download the verified release bundle (check SHA256SUMS with sha256sum -c SHA256SUMS) and run ./install.sh, or rebuild with cargo build --release --locked".to_string()
        }
    };

    (upgrade_command, rollback_note)
}

#[cfg(not(feature = "full"))]
/// How to update and how to go back. The scripts of the repository do both.
fn upgrade_instructions(is_windows: bool, install_mode: &str) -> (String, String) {
    let page = env!("CARGO_PKG_REPOSITORY");
    if install_mode == "source" {
        return ("git pull, then cargo build --release --locked -p eva-cli".into(), "Check out the tag of the older version and build it.".into());
    }
    if install_mode == "cargo" {
        let line = format!("cargo install --locked --force --git {page} eva-cli");
        return (line.clone(), format!("{line} --tag v<version>"));
    }
    let raw = page.replacen("https://github.com/", "https://raw.githubusercontent.com/", 1);
    let line = if is_windows { format!("irm {raw}/main/install.ps1 | iex") } else { format!("curl -fsSL {raw}/main/install.sh | sh") };
    (line, "Set EVA_VERSION to the older version and run the same line.".into())
}

pub(crate) fn run_update(args: &UpdateArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    let host = SystemUpdateHost;
    run_update_with_host(args, &host, json, style)
}

pub(crate) fn run_update_with_host(
    args: &UpdateArgs,
    host: &dyn UpdateHost,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let platform = host.platform();
    let exe = host.current_exe();
    let install_mode = detect_install_mode(exe.as_deref()).to_string();
    let (upgrade_command, rollback_note) = upgrade_instructions(host.is_windows(), &install_mode);

    // JSON without --check is the existing offline status interface.
    #[cfg(feature = "full")]
    if host.is_windows() && !json && !args.check && args.source.is_none() {
        if let Some(dir) = exe.as_deref().and_then(Path::parent) {
            if windows::managed(dir, &install_mode) && platform == "windows-x86_64" {
                out_line(&format!("Eva {current_version}. Checking for updates..."))?;
                let outcome = windows::update(host, dir, &current_version, &windows::SystemSetup);
                return match outcome {
                    Ok(message) => {
                        out_line(&message)?;
                        Ok(ExitCode::SUCCESS)
                    }
                    Err(message) => emit_error(&message, false, 1),
                };
            }
        }
    }

    let source_url = args
        .source
        .as_deref()
        .unwrap_or(DEFAULT_RELEASE_URL.as_str());

    if args.check || args.source.is_some() {
        if let Err(msg) = validate_source_url(source_url) {
            return emit_error(&msg, json, 1);
        }
    }

    let mut latest_version = None;
    let mut release_url = None;
    let mut update_available = None;
    let mut check_error = None;

    if args.check {
        match host.fetch_latest_release(source_url) {
            Ok(meta) => {
                let newer = is_newer_version(&current_version, &meta.tag_name);
                latest_version = Some(meta.tag_name);
                release_url = meta.html_url;
                update_available = Some(newer);
            }
            Err(err) => {
                check_error = Some(err);
            }
        }
    }

    let output = UpdateOutput {
        current_version,
        platform,
        install_mode,
        checked: args.check,
        source_url: args.check.then(|| source_url.to_string()),
        latest_version,
        release_url,
        update_available,
        check_error,
        upgrade_command,
        rollback_note,
    };

    if json {
        return print_json(&output);
    }

    out_line(&format!(
        "Eva {} ({}, install mode: {})",
        output.current_version,
        output.platform,
        output.install_mode
    ))?;

    if output.checked {
        if let Some(err) = &output.check_error {
            out_line(&style.yellow(&format!("Update check offline: {err}")))?;
        } else if let Some(latest) = &output.latest_version {
            if output.update_available == Some(true) {
                out_line(&style.green(&format!(
                    "Newer release available: {latest} (installed: {}).",
                    output.current_version
                )))?;
            } else {
                out_line(&style.green(&format!(
                    "You are up to date (latest release: {latest})."
                )))?;
                return Ok(ExitCode::SUCCESS);
            }
            if let Some(url) = &output.release_url {
                out_line(&format!("Release page: {url}"))?;
            }
        }
    } else {
        out_line("Run 'eva update --check' to check for a newer release over HTTPS.")?;
    }

    out_line(&format!("How to update: {}", output.upgrade_command))?;
    out_line(&format!("Rollback: {}", output.rollback_note))?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct FakeUpdateHost {
        exe: Option<PathBuf>,
        platform: String,
        is_windows: bool,
        release: Result<ReleaseMeta, String>,
    }

    impl UpdateHost for FakeUpdateHost {
        fn current_exe(&self) -> Option<PathBuf> {
            self.exe.clone()
        }

        fn platform(&self) -> String {
            self.platform.clone()
        }

        fn is_windows(&self) -> bool {
            self.is_windows
        }

        fn fetch_latest_release(&self, url: &str) -> Result<ReleaseMeta, String> {
            validate_source_url(url)?;
            self.release.clone()
        }
    }

    fn scratch_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "eva-update-unit-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detect_install_mode_distinguishes_bundle_source_and_cargo() {
        let dir = scratch_dir("mode");
        let exe = dir.join("eva");
        fs::write(&exe, b"").unwrap();
        assert_eq!(detect_install_mode(Some(&exe)), "cargo");

        fs::write(dir.join(INSTALLED_FILES_MARKER), b"eva\neva-d\n").unwrap();
        assert_eq!(detect_install_mode(Some(&exe)), "bundle");
        fs::write(dir.join(UNINSTALLER), b"").unwrap();
        assert_eq!(detect_install_mode(Some(&exe)), "installer");
        assert_eq!(detect_install_mode(Some(Path::new("/usr/bin/eva"))), "package");

        let source_exe = PathBuf::from("/home/user/demo-repo/target/debug/eva");
        assert_eq!(detect_install_mode(Some(&source_exe)), "source");

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(not(feature = "full"))]
    #[test]
    fn the_agent_is_updated_the_way_it_was_installed() {
        let how = |windows, mode| upgrade_instructions(windows, mode).0;
        assert!(how(false, "bundle").starts_with("curl -fsSL https://raw.githubusercontent.com/"), "{}", how(false, "bundle"));
        assert!(how(false, "bundle").ends_with("/main/install.sh | sh"));
        assert!(how(true, "bundle").ends_with("/main/install.ps1 | iex"));
        assert!(how(false, "cargo").starts_with("cargo install ") && how(true, "source").starts_with("git pull"));
    }

    #[cfg(feature = "full")]
    #[test]
    fn each_way_to_install_has_its_own_way_to_update() {
        for (mode, how) in [("installer", "setup.exe"), ("package", "sudo dnf install"), ("bundle", "install.")] {
            for windows in [true, false] {
                assert!(upgrade_instructions(windows, mode).0.contains(how), "{mode}");
            }
        }
    }

    #[test]
    fn default_release_url_is_the_public_repository() {
        let url = DEFAULT_RELEASE_URL.as_str();
        assert_eq!(url, release_url_for_repo(env!("CARGO_PKG_REPOSITORY")));
        #[cfg(feature = "full")]
        assert_eq!(url, "https://api.github.com/repos/jamesarslan/eva-agent-workspace/releases/latest");
        assert!(url.starts_with("https://api.github.com/repos/"), "{url}");
        assert!(url.ends_with("/releases/latest"), "{url}");
        assert_eq!(
            release_url_for_repo("https://github.com/demo-owner/demo-repo"),
            "https://api.github.com/repos/demo-owner/demo-repo/releases/latest"
        );
        assert_eq!(
            release_url_for_repo("https://github.com/demo-owner/demo-repo.git"),
            "https://api.github.com/repos/demo-owner/demo-repo/releases/latest"
        );
    }

    #[test]
    fn validate_source_url_enforces_strict_https() {
        assert!(validate_source_url(&DEFAULT_RELEASE_URL).is_ok());
        assert!(validate_source_url("https://example.com/releases/latest").is_ok());
        assert!(validate_source_url("http://example.com/releases/latest").is_err());
        assert!(validate_source_url("file:///tmp/release.json").is_err());
        assert!(validate_source_url("https://").is_err());
        assert!(validate_source_url("https://example.com/has space").is_err());
    }

    #[test]
    fn version_comparison_handles_v_prefix_and_semver() {
        assert!(is_newer_version("0.10.0", "v0.11.0"));
        assert!(is_newer_version("0.10.0", "1.0.0"));
        assert!(!is_newer_version("0.10.0", "v0.10.0"));
        assert!(!is_newer_version("0.10.0", "v0.9.9"));
    }

    #[test]
    fn a_mirror_is_only_for_an_explicit_check() {
        use clap::Parser;
        let mirror = "https://example.com/latest";
        assert!(crate::Cli::try_parse_from(["eva", "update", "--source", mirror]).is_err());
        assert!(crate::Cli::try_parse_from(["eva", "update", "--check", "--source", mirror]).is_ok());
    }

    #[test]
    fn run_update_check_rejects_non_https_source() {
        let host = FakeUpdateHost {
            exe: None,
            platform: "linux-x86_64".into(),
            is_windows: false,
            release: Ok(ReleaseMeta {
                tag_name: "v9.9.9".into(),
                html_url: None,
                ..Default::default()
            }),
        };
        let args = UpdateArgs {
            check: true,
            source: Some("http://example.com/releases/latest".into()),
        };
        let code = run_update_with_host(&args, &host, true, &Style::plain()).unwrap();
        assert_ne!(code, ExitCode::SUCCESS);
    }

    #[test]
    fn run_update_check_handles_update_available_and_offline_gracefully() {
        let dir = scratch_dir("check");
        fs::write(dir.join(INSTALLED_FILES_MARKER), b"eva\n").unwrap();
        let exe = dir.join("eva");
        fs::write(&exe, b"").unwrap();

        let host_ok = FakeUpdateHost {
            exe: Some(exe.clone()),
            platform: "linux-x86_64".into(),
            is_windows: false,
            release: Ok(ReleaseMeta {
                tag_name: "v9.9.9".into(),
                html_url: Some("https://example.com/releases/tag/v9.9.9".into()),
                ..Default::default()
            }),
        };
        let args = UpdateArgs {
            check: true,
            source: None,
        };
        let code = run_update_with_host(&args, &host_ok, false, &Style::plain()).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);

        let host_offline = FakeUpdateHost {
            exe: Some(exe),
            platform: "windows-x86_64".into(),
            is_windows: true,
            release: Err("Could not reach server (offline)".into()),
        };
        let code_off = run_update_with_host(&args, &host_offline, false, &Style::plain()).unwrap();
        assert_eq!(code_off, ExitCode::SUCCESS);

        let _ = fs::remove_dir_all(&dir);
    }
}

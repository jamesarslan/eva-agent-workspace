//! Build helpers for Eva: deterministic release bundles, verification, and size reports.
#![forbid(unsafe_code)]

pub mod agent_repo;
pub mod archive;
pub mod check;
pub mod docs_site;
pub mod linux_packages;
pub mod mac_app;
pub mod manifests;
pub mod notices;
pub mod runner;
pub mod scan;
pub mod sizes;

use std::fs;
use std::path::{Path, PathBuf};

use crate::archive::{
    format_sha256_file, format_sha256sums, sha256_hex, write_archive, ArchiveEntry, ArchiveFormat,
};
use crate::check::LICENCE_FILENAMES;
use crate::notices::{generate_notices, NOTICES_FILENAME};
use crate::runner::{
    build_release_command_for_os, git_commit_timestamp, shipped_bins_for_os, CommandRunner,
};
use crate::scan::{scan_binary_entries, scan_text_entries, HostPrivacyInfo};
use crate::sizes::{collect_binary_sizes, format_sizes_report};

/// Result of creating a release bundle.
#[derive(Debug, Clone)]
pub struct DistResult {
    pub bundle_path: PathBuf,
    pub sha256_path: PathBuf,
    pub sha256: String,
    pub size_bytes: u64,
}

/// Locate the workspace root directory from `CARGO_MANIFEST_DIR` (`crates/xtask`).
pub fn workspace_root() -> Result<PathBuf, String> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| "could not determine workspace root from CARGO_MANIFEST_DIR".to_string())
}

/// Read `[package].version` from `crates/eva-cli/Cargo.toml`.
pub fn read_eva_version(workspace_root: &Path) -> Result<String, String> {
    let manifest_path = workspace_root.join("crates/eva-cli/Cargo.toml");
    let raw = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("could not read `{}`: {e}", manifest_path.display()))?;
    let parsed: toml::Value = raw
        .parse()
        .map_err(|e| format!("could not parse `{}`: {e}", manifest_path.display()))?;
    let version = parsed
        .get("package")
        .and_then(|p| p.get("version"))
        .and_then(toml::Value::as_str)
        .ok_or_else(|| format!("missing [package].version in `{}`", manifest_path.display()))?;
    if version.trim().is_empty() {
        return Err(format!(
            "empty [package].version in `{}`",
            manifest_path.display()
        ));
    }
    Ok(version.to_string())
}

/// Return the top-level folder name inside a release archive (`eva-<version>-<os>-<arch>`).
pub fn bundle_top_dir(version: &str, os: &str, arch: &str) -> String {
    format!("eva-{version}-{os}-{arch}")
}

/// Return the bundle archive filename for `(version, os, arch)`.
pub fn bundle_filename(version: &str, os: &str, arch: &str) -> String {
    let format = ArchiveFormat::for_os(os);
    format!("{}{}", bundle_top_dir(version, os, arch), format.extension())
}

/// Return the default release bundle path under `target/dist/` for `(os, arch)`.
pub fn default_bundle_path(workspace_root: &Path, os: &str, arch: &str) -> Result<PathBuf, String> {
    let version = read_eva_version(workspace_root)?;
    let filename = bundle_filename(&version, os, arch);
    Ok(workspace_root.join("target/dist").join(filename))
}

/// Verify that every workspace crate whose name starts with `eva-`, plus `xtask`,
/// carries the same `[package].version` as `crates/eva-cli/Cargo.toml`.
pub fn check_workspace_versions(workspace_root: &Path) -> Result<(), String> {
    let expected = read_eva_version(workspace_root)?;
    let root_manifest_path = workspace_root.join("Cargo.toml");
    let root_raw = fs::read_to_string(&root_manifest_path)
        .map_err(|e| format!("could not read `{}`: {e}", root_manifest_path.display()))?;
    let root_parsed: toml::Value = root_raw
        .parse()
        .map_err(|e| format!("could not parse `{}`: {e}", root_manifest_path.display()))?;
    let members = root_parsed
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(toml::Value::as_array)
        .ok_or_else(|| {
            format!(
                "missing [workspace].members in `{}`",
                root_manifest_path.display()
            )
        })?;

    let mut checked = 0usize;
    let mut mismatched = Vec::new();
    for member in members {
        let member_rel = member
            .as_str()
            .ok_or_else(|| "non-string entry in [workspace].members".to_string())?;
        let manifest_path = workspace_root.join(member_rel).join("Cargo.toml");
        let raw = fs::read_to_string(&manifest_path)
            .map_err(|e| format!("could not read `{}`: {e}", manifest_path.display()))?;
        let parsed: toml::Value = raw
            .parse()
            .map_err(|e| format!("could not parse `{}`: {e}", manifest_path.display()))?;
        let package = parsed
            .get("package")
            .ok_or_else(|| format!("missing [package] in `{}`", manifest_path.display()))?;
        let name = package
            .get("name")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| format!("missing [package].name in `{}`", manifest_path.display()))?;
        if !name.starts_with("eva-") && name != "xtask" {
            continue;
        }
        let version = package
            .get("version")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| {
                format!(
                    "missing [package].version in `{}`",
                    manifest_path.display()
                )
            })?;
        checked += 1;
        if version != expected {
            mismatched.push(format!("{name} ({version})"));
        }
    }

    if checked == 0 {
        return Err("no eva-* or xtask workspace members were found to check".to_string());
    }
    if !mismatched.is_empty() {
        mismatched.sort();
        return Err(format!(
            "Workspace crates do not all match crates/eva-cli version {expected}: {}",
            mismatched.join(", ")
        ));
    }
    Ok(())
}

/// Find the repository's licence file, if one exists at the workspace root.
pub fn find_licence_file(workspace_root: &Path) -> Result<Option<(String, String)>, String> {
    for name in LICENCE_FILENAMES {
        let path = workspace_root.join(name);
        if path.is_file() {
            let content = fs::read_to_string(&path)
                .map_err(|e| format!("could not read licence file `{}`: {e}", path.display()))?;
            return Ok(Some((name.to_string(), content)));
        }
    }
    Ok(None)
}

/// Build the shipped release binaries with path-prefix remapping enabled.
pub fn build_release_binaries(
    workspace_root: &Path,
    runner: &dyn CommandRunner,
) -> Result<(), String> {
    build_release_binaries_for_os(workspace_root, runner, std::env::consts::OS)
}

/// Build the target OS's shipped release binaries with path-prefix remapping enabled.
pub fn build_release_binaries_for_os(
    workspace_root: &Path,
    runner: &dyn CommandRunner,
    os: &str,
) -> Result<(), String> {
    let home_dir = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let cargo_home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    let existing_flags = std::env::var("CARGO_ENCODED_RUSTFLAGS").ok();

    let spec = build_release_command_for_os(
        workspace_root,
        home_dir.as_deref(),
        cargo_home.as_deref(),
        existing_flags.as_deref(),
        os,
    );
    let out = runner.run(&spec)?;
    if !out.success() {
        let detail = if out.stderr.trim().is_empty() {
            out.stdout.trim()
        } else {
            out.stderr.trim()
        };
        return Err(format!(
            "cargo release build failed (exit {}): {detail}",
            out.status_code
        ));
    }
    Ok(())
}

/// Build the release binaries and package them into `target/dist/<bundle>` with `.sha256`.
pub fn run_dist(
    workspace_root: &Path,
    runner: &dyn CommandRunner,
    os: &str,
    arch: &str,
    privacy_info: &HostPrivacyInfo,
) -> Result<DistResult, String> {
    let version = read_eva_version(workspace_root)?;
    let readme_path = workspace_root.join("dist-notes/README.txt");
    let readme_text = fs::read_to_string(&readme_path)
        .map_err(|e| format!("could not read `{}`: {e}", readme_path.display()))?;
    let version_text = format!("{version}\n");
    let licence = find_licence_file(workspace_root)?;
    // The licences of the third-party crates; also refuses crates outside the licence policy.
    let notices_text = generate_notices(runner, workspace_root)?;

    let is_windows = os.eq_ignore_ascii_case("windows");
    let (install_script_name, install_script_executable) = if is_windows {
        ("install.ps1", false)
    } else {
        ("install.sh", true)
    };
    let install_script_path = workspace_root
        .join("dist-notes")
        .join(install_script_name);
    let install_script_text = fs::read_to_string(&install_script_path)
        .map_err(|e| format!("could not read `{}`: {e}", install_script_path.display()))?;

    // Scan every text file before building or writing the archive.
    let mut texts_to_scan: Vec<(&str, &str)> = vec![
        ("README.txt", readme_text.as_str()),
        ("VERSION", version_text.as_str()),
        (install_script_name, install_script_text.as_str()),
        (NOTICES_FILENAME, notices_text.as_str()),
    ];
    if let Some((ref name, ref content)) = licence {
        texts_to_scan.push((name.as_str(), content.as_str()));
    }
    scan_text_entries(texts_to_scan, privacy_info)?;

    build_release_binaries_for_os(workspace_root, runner, os)?;

    let exe_suffix = if is_windows { ".exe" } else { "" };
    let release_dir = workspace_root.join("target/release");

    let bins = shipped_bins_for_os(os);
    let mut entries = Vec::with_capacity(bins.len() + 6);
    for bin in bins {
        let bin_name = format!("{bin}{exe_suffix}");
        let bin_path = release_dir.join(&bin_name);
        let data = fs::read(&bin_path)
            .map_err(|e| format!("could not read built binary `{}`: {e}", bin_path.display()))?;
        entries.push(ArchiveEntry {
            path: format!("bin/{bin_name}"),
            data,
            executable: true,
        });
    }

    // Refuse to bundle if any compiled binary still contains the building computer's home path.
    scan_binary_entries(
        entries
            .iter()
            .map(|e| (e.path.as_str(), e.data.as_slice())),
        privacy_info,
    )?;

    entries.push(ArchiveEntry {
        path: "README.txt".to_string(),
        data: readme_text.into_bytes(),
        executable: false,
    });
    entries.push(ArchiveEntry {
        path: "VERSION".to_string(),
        data: version_text.into_bytes(),
        executable: false,
    });
    entries.push(ArchiveEntry {
        path: install_script_name.to_string(),
        data: install_script_text.into_bytes(),
        executable: install_script_executable,
    });
    entries.push(ArchiveEntry {
        path: NOTICES_FILENAME.to_string(),
        data: notices_text.into_bytes(),
        executable: false,
    });
    if let Some((name, content)) = licence {
        entries.push(ArchiveEntry {
            path: name,
            data: content.into_bytes(),
            executable: false,
        });
    }

    let sums_text = format_sha256sums(&entries);
    entries.push(ArchiveEntry {
        path: "SHA256SUMS".to_string(),
        data: sums_text.into_bytes(),
        executable: false,
    });

    let top_dir = bundle_top_dir(&version, os, arch);
    for entry in &mut entries {
        entry.path = format!("{top_dir}/{}", entry.path);
    }

    let mtime = git_commit_timestamp(runner, workspace_root);
    let format = ArchiveFormat::for_os(os);
    let archive_bytes = write_archive(format, &entries, mtime)?;
    let digest = sha256_hex(&archive_bytes);

    let dist_dir = workspace_root.join("target/dist");
    fs::create_dir_all(&dist_dir)
        .map_err(|e| format!("could not create `{}`: {e}", dist_dir.display()))?;

    let filename = bundle_filename(&version, os, arch);
    let bundle_path = dist_dir.join(&filename);
    let sha256_path = dist_dir.join(format!("{filename}.sha256"));

    fs::write(&bundle_path, &archive_bytes)
        .map_err(|e| format!("could not write `{}`: {e}", bundle_path.display()))?;
    fs::write(&sha256_path, format_sha256_file(&digest, &filename))
        .map_err(|e| format!("could not write `{}`: {e}", sha256_path.display()))?;

    Ok(DistResult {
        bundle_path,
        sha256_path,
        sha256: digest,
        size_bytes: archive_bytes.len() as u64,
    })
}

/// Ensure release binaries exist (building them if missing) and return the formatted size report.
pub fn run_sizes(
    workspace_root: &Path,
    runner: &dyn CommandRunner,
    exe_suffix: &str,
) -> Result<String, String> {
    let release_dir = workspace_root.join("target/release");
    let os = sizes::os_of(exe_suffix);
    let all_present = shipped_bins_for_os(os)
        .iter()
        .all(|bin| release_dir.join(format!("{bin}{exe_suffix}")).is_file());

    if !all_present {
        build_release_binaries_for_os(workspace_root, runner, os)?;
    }

    let sizes = collect_binary_sizes(&release_dir, exe_suffix)?;
    Ok(format_sizes_report(&sizes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_bundle_path_matches_host_archive_name() {
        let root = workspace_root().expect("workspace root");
        let version = read_eva_version(&root).expect("eva version");

        let win = default_bundle_path(&root, "windows", "x86_64").expect("windows path");
        assert_eq!(
            win,
            root.join("target/dist")
                .join(format!("eva-{version}-windows-x86_64.zip"))
        );

        let linux = default_bundle_path(&root, "linux", "x86_64").expect("linux path");
        assert_eq!(
            linux,
            root.join("target/dist")
                .join(format!("eva-{version}-linux-x86_64.tar.gz"))
        );
    }
}

//! Optional pinned installer for the Sculta 3D modelling CLI (`0.5.1`).
//!
//! Upstream Sculta is distributed separately under GPL-3.0-or-later and is never linked into Eva.
//! Eva fetches only the pinned unmodified release archive from GitHub over HTTPS, verifies the
//! archive size and SHA-256 before parsing, extracts only the CLI executable (never `sculta-mcp`),
//! verifies its size and SHA-256, and stores it privately under
//! `<data>/tools/sculta/0.5.1/<target>/sculta[.exe]`.

use super::{Offer, State};
use flate2::read::GzDecoder;
use ring::digest::{Context, SHA256};
use std::fs::{self, DirBuilder, File};
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tar::{Archive, EntryType};
use tempfile::NamedTempFile;
use zip::ZipArchive;

pub(super) const PART_PREFIX: &str = "sculta:";
const VERSION: &str = "0.5.1";
const BASE_URL: &str = "https://github.com/wrong-nebula/sculta/releases/download/v0.5.1";
const GITHUB_HOST: &str = "github.com";
const RELEASE_ASSETS_HOST: &str = "release-assets.githubusercontent.com";
const INSTALL_CMD: &str = "eva batteries install sculta";

const MAX_REDIRECTS: usize = 2;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_DEADLINE: Duration = Duration::from_secs(120);
const MAX_ARCHIVE_ALLOC: u64 = 16 * 1024 * 1024;
const COPY_BUF_SIZE: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArchiveKind {
    TarGz,
    Zip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Member<'a> {
    name: &'a str,
    size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Release<'a> {
    target: &'a str,
    archive_kind: ArchiveKind,
    archive_len: u64,
    archive_sha256: &'a str,
    cli_name: &'a str,
    cli_len: u64,
    cli_sha256: &'a str,
    members: &'a [Member<'a>],
}

const RELEASES: &[Release<'static>] = &[
    Release {
        target: "macos-aarch64",
        archive_kind: ArchiveKind::TarGz,
        archive_len: 5_618_962,
        archive_sha256: "2b716db7aa8a5c8d9ea62dedef3061edc72f3fa901c6db7712acef8a886c61db",
        cli_name: "sculta",
        cli_len: 5_547_664,
        cli_sha256: "9484e666d458ed818d4321fc40791a1c0df8aac7cd284b370ff2d98e394c341a",
        members: &[
            Member {
                name: "sculta",
                size: 5_547_664,
            },
            Member {
                name: "sculta-mcp",
                size: 5_349_136,
            },
        ],
    },
    Release {
        target: "linux-x86_64-musl",
        archive_kind: ArchiveKind::TarGz,
        archive_len: 6_748_125,
        archive_sha256: "21dab1a66b001a521b266c1b82877d50501f5e684f0ff15185d5ae989104d10d",
        cli_name: "sculta",
        cli_len: 7_346_184,
        cli_sha256: "d3bc1158380f010875fdbbeee04011630f69a3f8369b557be520b28473fac797",
        members: &[
            Member {
                name: "sculta",
                size: 7_346_184,
            },
            Member {
                name: "sculta-mcp",
                size: 7_104_552,
            },
        ],
    },
    Release {
        target: "windows-x86_64",
        archive_kind: ArchiveKind::Zip,
        archive_len: 7_083_116,
        archive_sha256: "34cb428eb7bfc8f0e9391e2efd12511395beeaa3183711d9cf2ead05947faf47",
        cli_name: "sculta.exe",
        cli_len: 8_516_608,
        cli_sha256: "94a038da7e9868b0b98cf42176a766965d8a6b55904fa8372da569d49391a947",
        members: &[
            Member {
                name: "sculta.exe",
                size: 8_516_608,
            },
            Member {
                name: "sculta-mcp.exe",
                size: 8_236_032,
            },
        ],
    },
    Release {
        target: "linux-aarch64-musl",
        archive_kind: ArchiveKind::TarGz,
        archive_len: 5_829_950,
        archive_sha256: "0e2cc8826fbde80d574904ae45d0b5c75a0caa07cf60f386275ad9edf77e4a6f",
        cli_name: "sculta",
        cli_len: 5_547_512,
        cli_sha256: "e277cc11f242b400b1c31ab757cfad8be2d5c2174a953e95aa9fdf425c5b387c",
        members: &[
            Member {
                name: "sculta",
                size: 5_547_512,
            },
            Member {
                name: "sculta-mcp",
                size: 5_350_936,
            },
        ],
    },
    Release {
        target: "macos-x86_64",
        archive_kind: ArchiveKind::TarGz,
        archive_len: 6_315_092,
        archive_sha256: "d4dc8c96ecd2ee7f537faac6452457b242644ac4697608940a7555526304956e",
        cli_name: "sculta",
        cli_len: 6_696_560,
        cli_sha256: "84b78b18bd5944521754a877028753eb4d9363aa98747f49051d368f60b9ebd1",
        members: &[
            Member {
                name: "sculta",
                size: 6_696_560,
            },
            Member {
                name: "sculta-mcp",
                size: 6_470_896,
            },
        ],
    },
];

impl<'a> Release<'a> {
    fn url(&self) -> String {
        let ext = match self.archive_kind {
            ArchiveKind::TarGz => "tar.gz",
            ArchiveKind::Zip => "zip",
        };
        format!("{BASE_URL}/sculta-{}.{ext}", self.target)
    }

    fn part_id(&self) -> String {
        format!("{PART_PREFIX}{VERSION}:{}", self.target)
    }

    fn megabytes(&self) -> u64 {
        self.cli_len.div_ceil(1_000_000)
    }

    fn dir_segments(&self) -> [&'a str; 4] {
        ["tools", "sculta", VERSION, self.target]
    }
}

fn release_for(os: &str, arch: &str) -> Option<&'static Release<'static>> {
    let target = match (os, arch) {
        ("macos", "aarch64") => "macos-aarch64",
        ("macos", "x86_64") => "macos-x86_64",
        ("linux", "x86_64") => "linux-x86_64-musl",
        ("linux", "aarch64") => "linux-aarch64-musl",
        ("windows", "x86_64") => "windows-x86_64",
        _ => return None,
    };
    RELEASES.iter().find(|release| release.target == target)
}

fn current_release() -> Option<&'static Release<'static>> {
    release_for(std::env::consts::OS, std::env::consts::ARCH)
}

fn release_from_part<'a, 'b>(part: &str, catalog: &'a [Release<'b>]) -> Option<&'a Release<'b>> {
    let rest = part.strip_prefix(PART_PREFIX)?;
    let (version, target) = rest.split_once(':')?;
    if version != VERSION {
        return None;
    }
    catalog.iter().find(|release| release.target == target)
}

/// Verify the pinned Sculta CLI inside Eva's data folder and return its absolute path.
/// Never falls back to `PATH`.
pub(crate) fn executable(data: &Path) -> Result<PathBuf, String> {
    let release = current_release().ok_or_else(unsupported_error)?;
    executable_for(data, release)
}

/// Cheap check for whether Eva's private pinned Sculta CLI appears installed and intact
/// (parent safety, file type, permissions, and exact byte length, without re-hashing).
pub(crate) fn installed(data: &Path) -> bool {
    let Some(release) = current_release() else {
        return false;
    };
    installed_for(data, release)
}

pub(super) fn look(data: &Path) -> (State, String, Option<Offer>, Option<String>) {
    look_for(data, current_release())
}

pub(super) fn install(data: &Path) -> Result<String, String> {
    let release = current_release().ok_or_else(unsupported_error)?;
    install_from(data, release, &GitHubSource)
}

pub(super) fn remove_part(data: &Path, part: &str) -> Result<(), String> {
    remove_part_from(data, part, RELEASES)
}

fn unsupported_error() -> String {
    format!("Sculta {VERSION} has no pinned release for this computer.")
}

fn missing_error() -> String {
    format!("Sculta is not installed yet. Install it with: {INSTALL_CMD}")
}

fn bad_archive() -> String {
    "The downloaded Sculta archive contained unexpected or unsafe content, so Eva did not install it."
        .to_string()
}

fn absolute_data_dir(data: &Path) -> Result<PathBuf, String> {
    if data.is_absolute() {
        Ok(data.to_path_buf())
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(data))
            .map_err(|e| format!("Eva could not resolve its data folder: {e}"))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Inspect {
    Ready(PathBuf),
    Missing,
    Refused(String),
}

fn look_for(
    data: &Path,
    release: Option<&Release<'_>>,
) -> (State, String, Option<Offer>, Option<String>) {
    let Some(release) = release else {
        return (State::Never, unsupported_error(), None, None);
    };
    match inspect_for(data, release, true) {
        Inspect::Ready(_) => (
            State::Ready,
            format!("Build and inspect 3D models with Sculta {VERSION}."),
            None,
            None,
        ),
        Inspect::Missing => (
            State::Missing,
            "Eva cannot build or inspect 3D models yet.".to_string(),
            Some(Offer {
                what: format!("Sculta CLI {VERSION} (GPL-3.0-or-later) from github.com"),
                megabytes: Some(release.megabytes()),
            }),
            None,
        ),
        Inspect::Refused(why) => (
            State::Missing,
            why,
            None,
            Some(format!(
                "Inspect or remove the unexpected path, then run: {INSTALL_CMD}"
            )),
        ),
    }
}

fn installed_for(data: &Path, release: &Release<'_>) -> bool {
    matches!(inspect_for(data, release, false), Inspect::Ready(_))
}

fn executable_for(data: &Path, release: &Release<'_>) -> Result<PathBuf, String> {
    match inspect_for(data, release, true) {
        Inspect::Ready(path) => Ok(path),
        Inspect::Missing => Err(missing_error()),
        Inspect::Refused(why) => Err(why),
    }
}

fn inspect_for(data: &Path, release: &Release<'_>, verify_hash: bool) -> Inspect {
    let abs_data = match absolute_data_dir(data) {
        Ok(path) => path,
        Err(why) => return Inspect::Refused(why),
    };
    let root_meta = match check_existing_root(&abs_data) {
        Ok(Some(meta)) => meta,
        Ok(None) => return Inspect::Missing,
        Err(why) => return Inspect::Refused(why),
    };
    let mut dir = abs_data;
    for seg in release.dir_segments() {
        dir = dir.join(seg);
        match check_existing_dir(&dir, &root_meta) {
            Ok(true) => {}
            Ok(false) => return Inspect::Missing,
            Err(why) => return Inspect::Refused(why),
        }
    }
    let exe_path = dir.join(release.cli_name);
    match check_exe_file(&exe_path, &root_meta, release, verify_hash) {
        Ok(true) => Inspect::Ready(exe_path),
        Ok(false) => Inspect::Missing,
        Err(why) => Inspect::Refused(why),
    }
}

/// Inspect `data` itself without creating anything. Returns `Ok(None)` when absent.
fn check_existing_root(data: &Path) -> Result<Option<fs::Metadata>, String> {
    match fs::symlink_metadata(data) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "Refused to use Sculta because Eva's data folder is a symlink. Fix the folder and run: {INSTALL_CMD}"
                ));
            }
            if !meta.is_dir() {
                return Err(format!(
                    "Refused to use Sculta because Eva's data path is not a folder. Fix the path and run: {INSTALL_CMD}"
                ));
            }
            check_root_unix_safety(&meta)?;
            Ok(Some(meta))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("Eva could not inspect its data folder: {err}")),
    }
}

/// Inspect one Eva-owned parent directory. Returns `Ok(false)` when absent.
fn check_existing_dir(dir: &Path, root_meta: &fs::Metadata) -> Result<bool, String> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "Refused to use Sculta because a symlink was found in Eva's Sculta folder. Remove the unexpected link and run: {INSTALL_CMD}"
                ));
            }
            if !meta.is_dir() {
                return Err(format!(
                    "Refused to use Sculta because an expected parent folder is not a directory. Remove the unexpected path and run: {INSTALL_CMD}"
                ));
            }
            check_child_dir_unix_safety(&meta, root_meta)?;
            Ok(true)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(format!("Eva could not inspect {}: {err}", dir.display())),
    }
}

fn check_exe_file(
    exe_path: &Path,
    root_meta: &fs::Metadata,
    release: &Release<'_>,
    verify_hash: bool,
) -> Result<bool, String> {
    let lmeta = match fs::symlink_metadata(exe_path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(format!("Eva could not inspect Sculta: {err}")),
    };
    if lmeta.file_type().is_symlink() {
        return Err(format!(
            "Refused to use Sculta because the installed file is a symlink. Remove the unexpected link and run: {INSTALL_CMD}"
        ));
    }
    if !lmeta.is_file() {
        return Err(format!(
            "Refused to use Sculta because the installed path is not a regular file. Remove the unexpected path and run: {INSTALL_CMD}"
        ));
    }
    check_file_unix_safety(&lmeta, root_meta, true)?;
    if lmeta.len() != release.cli_len {
        return Err(format!(
            "Refused to use Sculta because the installed file does not match the pinned {VERSION} release. Remove the unexpected file and run: {INSTALL_CMD}"
        ));
    }
    if verify_hash {
        verify_file_bytes(exe_path, &lmeta, release)?;
    }
    Ok(true)
}

fn verify_file_bytes(
    exe_path: &Path,
    lmeta: &fs::Metadata,
    release: &Release<'_>,
) -> Result<(), String> {
    let file = File::open(exe_path).map_err(|err| {
        format!(
            "Eva could not open the installed Sculta file: {err}. Reinstall with: {INSTALL_CMD}"
        )
    })?;
    let fmeta = file.metadata().map_err(|err| {
        format!("Eva could not inspect the open Sculta file: {err}. Reinstall with: {INSTALL_CMD}")
    })?;
    if !fmeta.is_file() || fmeta.len() != release.cli_len {
        return Err(format!(
            "Refused to use Sculta because the installed file changed during verification. Remove the unexpected file and run: {INSTALL_CMD}"
        ));
    }
    check_same_file_unix(lmeta, &fmeta)?;

    let mut ctx = Context::new(&SHA256);
    let mut limited = file.take(release.cli_len.saturating_add(1));
    let mut buf = [0u8; COPY_BUF_SIZE];
    let mut total: u64 = 0;
    loop {
        let n = limited.read(&mut buf).map_err(|err| {
            format!("Eva could not read the installed Sculta file: {err}. Reinstall with: {INSTALL_CMD}")
        })?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > release.cli_len {
            return Err(format!(
                "Refused to use Sculta because the installed file does not match the pinned {VERSION} release. Remove the unexpected file and run: {INSTALL_CMD}"
            ));
        }
        ctx.update(&buf[..n]);
    }
    if total != release.cli_len || encode_hex(ctx.finish().as_ref()) != release.cli_sha256 {
        return Err(format!(
            "Refused to use Sculta because the installed file does not match the pinned {VERSION} release. Remove the unexpected file and run: {INSTALL_CMD}"
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn check_root_unix_safety(meta: &fs::Metadata) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    if meta.permissions().mode() & 0o022 != 0 {
        return Err(format!(
            "Refused to use Sculta because Eva's data folder is writable by other users. Fix its permissions and run: {INSTALL_CMD}"
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_root_unix_safety(_meta: &fs::Metadata) -> Result<(), String> {
    Ok(())
}

#[cfg(unix)]
fn check_child_dir_unix_safety(
    meta: &fs::Metadata,
    root_meta: &fs::Metadata,
) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    if meta.uid() != root_meta.uid() || meta.permissions().mode() & 0o022 != 0 {
        return Err(format!(
            "Refused to use Sculta because a parent folder has unsafe ownership or permissions. Fix the folder and run: {INSTALL_CMD}"
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_child_dir_unix_safety(
    _meta: &fs::Metadata,
    _root_meta: &fs::Metadata,
) -> Result<(), String> {
    Ok(())
}

#[cfg(unix)]
fn check_file_unix_safety(
    meta: &fs::Metadata,
    root_meta: &fs::Metadata,
    require_exec: bool,
) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let mode = meta.permissions().mode();
    if meta.uid() != root_meta.uid() || meta.nlink() != 1 || mode & 0o022 != 0 {
        return Err(format!(
            "Refused to use Sculta because the installed file has unsafe ownership, links, or permissions. Remove the unexpected file and run: {INSTALL_CMD}"
        ));
    }
    if require_exec && mode & 0o100 == 0 {
        return Err(format!(
            "Refused to use Sculta because the installed file is not executable. Remove the file and run: {INSTALL_CMD}"
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_file_unix_safety(
    _meta: &fs::Metadata,
    _root_meta: &fs::Metadata,
    _require_exec: bool,
) -> Result<(), String> {
    Ok(())
}

#[cfg(unix)]
fn check_same_file_unix(lmeta: &fs::Metadata, fmeta: &fs::Metadata) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    if lmeta.dev() != fmeta.dev() || lmeta.ino() != fmeta.ino() {
        return Err(format!(
            "Refused to use Sculta because the file changed while being checked. Remove the unexpected path and run: {INSTALL_CMD}"
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_same_file_unix(_lmeta: &fs::Metadata, _fmeta: &fs::Metadata) -> Result<(), String> {
    Ok(())
}

fn create_private_dir(path: &Path, recursive: bool) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    if recursive {
        builder.recursive(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

#[cfg(unix)]
fn set_executable_permissions(file: &File) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(0o700))
        .map_err(|err| format!("Eva could not set private permissions on Sculta: {err}"))
}

#[cfg(not(unix))]
fn set_executable_permissions(_file: &File) -> Result<(), String> {
    Ok(())
}

/// Network abstraction for downloading release archives, injectable in tests.
enum FetchStep {
    Ok {
        body: Box<dyn Read + Send + Sync>,
        content_length: Option<u64>,
    },
    Redirect(String),
    Status(u16),
}

trait Source {
    fn get(&self, url: &str) -> Result<FetchStep, String>;
}

struct GitHubSource;

impl Source for GitHubSource {
    fn get(&self, url: &str) -> Result<FetchStep, String> {
        let agent = ureq::AgentBuilder::new()
            .https_only(true)
            .redirects(0)
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_read(READ_TIMEOUT)
            .timeout_write(WRITE_TIMEOUT)
            .build();
        let request = agent
            .get(url)
            .set("Accept-Encoding", "identity")
            .set("User-Agent", &format!("eva/{}", env!("CARGO_PKG_VERSION")));
        let response = match request.call() {
            Ok(resp) => resp,
            Err(ureq::Error::Status(_, resp)) => resp,
            Err(ureq::Error::Transport(_)) => {
                // Never forward transport errors verbatim: they can embed redirect URLs or signed query keys.
                return Err(
                    "Could not download Sculta from GitHub. Check your internet connection and try again."
                        .to_string(),
                );
            }
        };
        let status = response.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = response
                .header("location")
                .ok_or_else(|| {
                    "Refused an unexpected redirect while downloading Sculta.".to_string()
                })?
                .to_string();
            return Ok(FetchStep::Redirect(location));
        }
        if status == 200 {
            let content_length = response
                .header("content-length")
                .and_then(|value| value.trim().parse::<u64>().ok());
            return Ok(FetchStep::Ok {
                body: response.into_reader(),
                content_length,
            });
        }
        Ok(FetchStep::Status(status))
    }
}

/// Strictly validate an HTTPS URL for an exact allowed host without ever revealing the URL.
fn validate_https_url(raw: &str, allowed_host: &str, allow_query: bool) -> Result<(), ()> {
    if raw.is_empty()
        || raw
            .bytes()
            .any(|b| b <= 0x20 || b == 0x7f || b == b'\\' || b == b'#')
    {
        return Err(());
    }
    let rest = raw.strip_prefix("https://").ok_or(())?;
    let slash = rest.find('/').ok_or(())?;
    let authority = &rest[..slash];
    let path_and_query = &rest[slash..];
    if authority.is_empty() || authority.contains('@') || authority.contains(['?', '[', ']']) {
        return Err(());
    }
    let host = match authority.split_once(':') {
        Some((host, "443")) => host,
        Some(_) => return Err(()),
        None => authority,
    };
    if !host.eq_ignore_ascii_case(allowed_host) {
        return Err(());
    }
    if !allow_query && path_and_query.contains('?') {
        return Err(());
    }
    let path_only = path_and_query
        .split_once('?')
        .map_or(path_and_query, |(path, _)| path);
    if path_only.split('/').any(|seg| seg == ".." || seg == ".") {
        return Err(());
    }
    Ok(())
}

fn download_archive(release: &Release<'_>, source: &dyn Source) -> Result<Vec<u8>, String> {
    let initial_url = release.url();
    validate_https_url(&initial_url, GITHUB_HOST, false).map_err(|()| {
        "Refused to download Sculta from an unexpected release address.".to_string()
    })?;

    let mut current = initial_url;
    let deadline = Instant::now() + DOWNLOAD_DEADLINE;

    for hop in 0..=MAX_REDIRECTS {
        if Instant::now() > deadline {
            return Err(
                "Downloading Sculta timed out. Check your internet connection and try again."
                    .to_string(),
            );
        }
        match source.get(&current)? {
            FetchStep::Redirect(location) => {
                if hop == MAX_REDIRECTS {
                    return Err(
                        "GitHub redirected too many times while downloading Sculta. Try again later."
                            .to_string(),
                    );
                }
                validate_https_url(&location, RELEASE_ASSETS_HOST, true).map_err(|()| {
                    "Refused an unexpected redirect while downloading Sculta.".to_string()
                })?;
                current = location;
            }
            FetchStep::Status(status) => {
                return Err(format!(
                    "GitHub returned HTTP {status} while downloading Sculta. Try again later."
                ));
            }
            FetchStep::Ok {
                mut body,
                content_length,
            } => {
                if let Some(len) = content_length {
                    if len != release.archive_len {
                        return Err(
                            "The downloaded Sculta archive did not match the expected size, so Eva did not install it. Try again."
                                .to_string(),
                        );
                    }
                }
                return read_and_verify_archive(&mut *body, release, deadline);
            }
        }
    }

    Err("GitHub redirected too many times while downloading Sculta. Try again later.".to_string())
}

fn read_and_verify_archive<R: Read + ?Sized>(
    body: &mut R,
    release: &Release<'_>,
    deadline: Instant,
) -> Result<Vec<u8>, String> {
    let cap = release.archive_len.min(MAX_ARCHIVE_ALLOC) as usize;
    let mut out = Vec::with_capacity(cap);
    let mut ctx = Context::new(&SHA256);
    let mut buf = [0u8; COPY_BUF_SIZE];
    let mut limited = body.take(release.archive_len.saturating_add(1));

    loop {
        if Instant::now() > deadline {
            return Err(
                "Downloading Sculta timed out. Check your internet connection and try again."
                    .to_string(),
            );
        }
        let n = limited.read(&mut buf).map_err(|_| {
            "Could not finish downloading Sculta from GitHub. Check your internet connection and try again."
                .to_string()
        })?;
        if n == 0 {
            break;
        }
        if (out.len() as u64).saturating_add(n as u64) > release.archive_len {
            return Err(
                "The downloaded Sculta archive did not match the expected size, so Eva did not install it. Try again."
                    .to_string(),
            );
        }
        ctx.update(&buf[..n]);
        out.extend_from_slice(&buf[..n]);
    }

    if out.len() as u64 != release.archive_len {
        return Err(
            "The downloaded Sculta archive did not match the expected size, so Eva did not install it. Try again."
                .to_string(),
        );
    }
    if encode_hex(ctx.finish().as_ref()) != release.archive_sha256 {
        return Err(
            "The downloaded Sculta archive failed its SHA-256 check, so Eva did not install it. Try again."
                .to_string(),
        );
    }
    Ok(out)
}

struct BoundedReader<R> {
    inner: R,
    remaining: u64,
}

impl<R> BoundedReader<R> {
    fn new(inner: R, limit: u64) -> Self {
        Self {
            inner,
            remaining: limit,
        }
    }
}

impl<R: Read> Read for BoundedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let max_read = self.remaining.saturating_add(1).min(buf.len() as u64) as usize;
        let n = self.inner.read(&mut buf[..max_read])?;
        if n as u64 > self.remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "decompressed stream exceeded limit",
            ));
        }
        self.remaining -= n as u64;
        Ok(n)
    }
}

fn max_tar_decompressed_bytes(release: &Release<'_>) -> u64 {
    let entries: u64 = release
        .members
        .iter()
        .map(|member| {
            member
                .size
                .div_ceil(512)
                .saturating_mul(512)
                .saturating_add(4096)
        })
        .fold(0u64, u64::saturating_add);
    entries.saturating_add(65_536)
}

fn match_member(release: &Release<'_>, name: &str, seen: &mut [bool]) -> Result<usize, String> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':', '\0']) {
        return Err(bad_archive());
    }
    let idx = release
        .members
        .iter()
        .position(|member| member.name == name)
        .ok_or_else(bad_archive)?;
    if seen[idx] {
        return Err(bad_archive());
    }
    seen[idx] = true;
    Ok(idx)
}

fn read_exact_bounded<R: Read>(reader: &mut R, expected: u64) -> Result<Vec<u8>, String> {
    let cap = usize::try_from(expected).map_err(|_| bad_archive())?;
    let mut out = Vec::with_capacity(cap.min(MAX_ARCHIVE_ALLOC as usize));
    let mut limited = reader.take(expected.saturating_add(1));
    limited.read_to_end(&mut out).map_err(|_| bad_archive())?;
    if out.len() as u64 != expected {
        return Err(bad_archive());
    }
    Ok(out)
}

fn drain_exact_bounded<R: Read>(reader: &mut R, expected: u64) -> Result<(), String> {
    let mut limited = reader.take(expected.saturating_add(1));
    let mut buf = [0u8; 8192];
    let mut total: u64 = 0;
    loop {
        let n = limited.read(&mut buf).map_err(|_| bad_archive())?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > expected {
            return Err(bad_archive());
        }
    }
    if total != expected {
        return Err(bad_archive());
    }
    Ok(())
}

fn verify_cli_bytes(bytes: &[u8], release: &Release<'_>) -> Result<(), String> {
    if bytes.len() as u64 != release.cli_len {
        return Err(bad_archive());
    }
    if sha256_hex(bytes) != release.cli_sha256 {
        return Err(
            "The Sculta program inside the archive failed its SHA-256 check, so Eva did not install it."
                .to_string(),
        );
    }
    Ok(())
}

fn extract_cli(archive_bytes: &[u8], release: &Release<'_>) -> Result<Vec<u8>, String> {
    match release.archive_kind {
        ArchiveKind::TarGz => extract_from_tar_gz(archive_bytes, release),
        ArchiveKind::Zip => extract_from_zip(archive_bytes, release),
    }
}

fn extract_from_tar_gz(archive_bytes: &[u8], release: &Release<'_>) -> Result<Vec<u8>, String> {
    let decoder = GzDecoder::new(Cursor::new(archive_bytes));
    let bounded = BoundedReader::new(decoder, max_tar_decompressed_bytes(release));
    let mut archive = Archive::new(bounded);
    let mut seen = vec![false; release.members.len()];
    let mut cli_bytes: Option<Vec<u8>> = None;

    {
        let entries = archive.entries().map_err(|_| bad_archive())?;
        for item in entries {
            let mut entry = item.map_err(|_| bad_archive())?;
            if entry.header().entry_type() != EntryType::Regular {
                return Err(bad_archive());
            }
            let name = {
                let raw = entry.path_bytes();
                std::str::from_utf8(raw.as_ref())
                    .map_err(|_| bad_archive())?
                    .to_string()
            };
            let idx = match_member(release, &name, &mut seen)?;
            let expected_size = release.members[idx].size;
            let header_size = entry.header().size().map_err(|_| bad_archive())?;
            if header_size != expected_size {
                return Err(bad_archive());
            }
            if name == release.cli_name {
                let bytes = read_exact_bounded(&mut entry, expected_size)?;
                verify_cli_bytes(&bytes, release)?;
                cli_bytes = Some(bytes);
            } else {
                drain_exact_bounded(&mut entry, expected_size)?;
            }
        }
    }

    if !seen.iter().all(|&found| found) {
        return Err(bad_archive());
    }
    let cli_bytes = cli_bytes.ok_or_else(bad_archive)?;

    // Drain any remaining bytes in the gzip stream to verify the trailer CRC/size within bounds.
    let mut tail_reader = archive.into_inner();
    let mut tail = [0u8; 4096];
    loop {
        match tail_reader.read(&mut tail) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => return Err(bad_archive()),
        }
    }

    Ok(cli_bytes)
}

fn extract_from_zip(archive_bytes: &[u8], release: &Release<'_>) -> Result<Vec<u8>, String> {
    let mut zip = ZipArchive::new(Cursor::new(archive_bytes)).map_err(|_| bad_archive())?;
    if zip.len() != release.members.len() {
        return Err(bad_archive());
    }
    let mut seen = vec![false; release.members.len()];
    let mut cli_bytes: Option<Vec<u8>> = None;

    for idx in 0..zip.len() {
        let mut entry = zip.by_index(idx).map_err(|_| bad_archive())?;
        if entry.is_dir() {
            return Err(bad_archive());
        }
        if let Some(mode) = entry.unix_mode() {
            let kind = mode & 0o170000;
            if kind != 0 && kind != 0o100000 {
                return Err(bad_archive());
            }
        }
        let name = entry.name().map_err(|_| bad_archive())?.into_owned();
        let member_idx = match_member(release, &name, &mut seen)?;
        let expected_size = release.members[member_idx].size;
        if name == release.cli_name {
            let bytes = read_exact_bounded(&mut entry, expected_size)?;
            verify_cli_bytes(&bytes, release)?;
            cli_bytes = Some(bytes);
        } else {
            drain_exact_bounded(&mut entry, expected_size)?;
        }
    }

    if !seen.iter().all(|&found| found) {
        return Err(bad_archive());
    }
    cli_bytes.ok_or_else(bad_archive)
}

/// Validate existing parents and ensure no target file exists before downloading.
fn precheck_install_target(abs_data: &Path, release: &Release<'_>) -> Result<(), String> {
    let Some(root_meta) = check_existing_root(abs_data)? else {
        return Ok(());
    };
    let mut dir = abs_data.to_path_buf();
    for seg in release.dir_segments() {
        dir = dir.join(seg);
        if !check_existing_dir(&dir, &root_meta)? {
            return Ok(());
        }
    }
    let exe_path = dir.join(release.cli_name);
    match fs::symlink_metadata(&exe_path) {
        Ok(_) => Err(format!(
            "Refused to overwrite an existing file at Eva's Sculta path. Remove it first, then run: {INSTALL_CMD}"
        )),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("Eva could not inspect {}: {err}", exe_path.display())),
    }
}

/// Create missing Eva-owned parent directories privately and verify every segment.
fn ensure_private_target_dir(abs_data: &Path, release: &Release<'_>) -> Result<PathBuf, String> {
    let root_meta = match check_existing_root(abs_data)? {
        Some(meta) => meta,
        None => {
            create_private_dir(abs_data, true)
                .map_err(|err| format!("Eva could not create its data folder: {err}"))?;
            check_existing_root(abs_data)?
                .ok_or_else(|| "Eva could not verify its newly created data folder.".to_string())?
        }
    };
    let mut dir = abs_data.to_path_buf();
    for seg in release.dir_segments() {
        dir = dir.join(seg);
        if !check_existing_dir(&dir, &root_meta)? {
            match create_private_dir(&dir, false) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => {
                    return Err(format!("Eva could not create {}: {err}", dir.display()));
                }
            }
            if !check_existing_dir(&dir, &root_meta)? {
                return Err(format!(
                    "Eva could not verify the newly created folder {}.",
                    dir.display()
                ));
            }
        }
    }
    Ok(dir)
}

fn install_from(data: &Path, release: &Release<'_>, source: &dyn Source) -> Result<String, String> {
    let abs_data = absolute_data_dir(data)?;
    precheck_install_target(&abs_data, release)?;

    let archive_bytes = download_archive(release, source)?;
    let cli_bytes = extract_cli(&archive_bytes, release)?;

    let target_dir = ensure_private_target_dir(&abs_data, release)?;
    let exe_path = target_dir.join(release.cli_name);

    let mut tmp = NamedTempFile::new_in(&target_dir)
        .map_err(|err| format!("Eva could not create a temporary file for Sculta: {err}"))?;
    tmp.write_all(&cli_bytes)
        .and_then(|()| tmp.flush())
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|err| format!("Eva could not write Sculta to disk: {err}"))?;
    set_executable_permissions(tmp.as_file())?;

    // Re-check parent chain right before publishing atomically with no-clobber.
    precheck_install_target(&abs_data, release)?;
    tmp.persist_noclobber(&exe_path).map_err(|err| {
        if err.error.kind() == io::ErrorKind::AlreadyExists {
            format!(
                "Refused to overwrite an existing file at Eva's Sculta path. Remove it first, then run: {INSTALL_CMD}"
            )
        } else {
            format!("Eva could not finish installing Sculta: {}", err.error)
        }
    })?;

    executable_for(&abs_data, release)?;
    Ok(release.part_id())
}

fn remove_part_from(data: &Path, part: &str, catalog: &[Release<'_>]) -> Result<(), String> {
    let release = release_from_part(part, catalog)
        .ok_or_else(|| "Refused to remove an unrecognized Sculta install record.".to_string())?;
    let abs_data = absolute_data_dir(data)?;
    let Some(root_meta) =
        check_existing_root(&abs_data).map_err(|_| remove_unsafe_parent_error())?
    else {
        return Ok(());
    };

    let mut dirs = Vec::with_capacity(4);
    let mut cur = abs_data;
    for seg in release.dir_segments() {
        cur = cur.join(seg);
        match check_existing_dir(&cur, &root_meta) {
            Ok(true) => dirs.push(cur.clone()),
            Ok(false) => {
                prune_empty_dirs(&dirs);
                return Ok(());
            }
            Err(_) => return Err(remove_unsafe_parent_error()),
        }
    }

    let exe_path = cur.join(release.cli_name);
    match fs::symlink_metadata(&exe_path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            prune_empty_dirs(&dirs);
            Ok(())
        }
        Err(err) => Err(format!(
            "Eva could not inspect {}: {err}",
            exe_path.display()
        )),
        Ok(lmeta) => {
            if lmeta.file_type().is_symlink() || !lmeta.is_file() {
                return Err(format!(
                    "Refused to remove Sculta because the path does not match the pinned {VERSION} release."
                ));
            }
            check_file_unix_safety(&lmeta, &root_meta, false).map_err(|_| {
                format!(
                    "Refused to remove Sculta because the file does not match the pinned {VERSION} release."
                )
            })?;
            if lmeta.len() != release.cli_len {
                return Err(format!(
                    "Refused to remove Sculta because the file does not match the pinned {VERSION} release."
                ));
            }
            verify_file_bytes(&exe_path, &lmeta, release).map_err(|_| {
                format!(
                    "Refused to remove Sculta because the file does not match the pinned {VERSION} release."
                )
            })?;

            fs::remove_file(&exe_path)
                .map_err(|err| format!("Eva could not remove Sculta: {err}"))?;
            prune_empty_dirs(&dirs);
            Ok(())
        }
    }
}

fn remove_unsafe_parent_error() -> String {
    "Refused to remove Sculta because its folder contains a symlink or unsafe permissions."
        .to_string()
}

/// Remove only empty Eva-owned directories from deepest upward, preserving any unknown files.
fn prune_empty_dirs(dirs: &[PathBuf]) {
    for dir in dirs.iter().rev() {
        let Ok(meta) = fs::symlink_metadata(dir) else {
            break;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            break;
        }
        let Ok(mut entries) = fs::read_dir(dir) else {
            break;
        };
        if entries.next().is_some() {
            break;
        }
        if fs::remove_dir(dir).is_err() {
            break;
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut ctx = Context::new(&SHA256);
    ctx.update(bytes);
    encode_hex(ctx.finish().as_ref())
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests;

//! Safe, bounded loading of local inline PNG images from a conversation's own project folder.

use crate::chat::commands::shared::Spot;
use crate::chat::commands::Surface;
use crate::chat::turn::TurnEvent;
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt as CapMetadataExt, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use eva_tui::{ImageProtocol, Keys, Paint, Screen};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
#[cfg(windows)]
use std::path::Prefix;
use std::sync::mpsc::Sender;
use std::sync::Arc;

/// At most this many inline image attempts are performed during a single turn.
pub(crate) const MAX_TURN_IMAGES: usize = 3;

/// Maximum PNG file size loaded for inline display (8 MiB).
pub(crate) const IMAGE_LIMIT: u64 = 8 * 1024 * 1024;

const MAX_TARGET_LEN: usize = 512;
const MAX_NAME_LEN: usize = 128;
const MAX_PATH_DEPTH: usize = 8;

#[cfg(windows)]
const FILE_ATTRIBUTE_HIDDEN: u32 = 0x0002;
#[cfg(windows)]
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x0004;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

/// Reads a validated local inline PNG from the conversation's project folder.
pub(crate) trait ImageSource {
    /// Load and decode an inline PNG referenced by `target` relative to `project_folder`.
    /// Returns `None` if the project folder is unavailable or disallowed, `target` is not a safe
    /// project PNG path, any filesystem safety check fails, the file exceeds 8 MiB, or the bytes
    /// do not decode as a valid PNG.
    fn load(&self, project_folder: &Path, target: &str) -> Option<eva_tui::InlinePicture>;
}

/// Production loader that reads directly from the local conversation folder via `cap-std`.
pub(crate) struct LocalImages;

impl ImageSource for LocalImages {
    fn load(&self, project_folder: &Path, target: &str) -> Option<eva_tui::InlinePicture> {
        let bytes = read_project_png(project_folder, target)?;
        eva_tui::InlinePicture::from_png(&bytes)
    }
}

/// Whether a daemon base URL points strictly to this computer (loopback). Remote daemons must
/// never trigger local project file opens.
#[cfg(feature = "full")]
pub(crate) fn is_loopback_url(base_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(base_url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    match parsed.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Validate `target` against `project_folder` and return its safe relative path components:
/// `[NAME.png]`, `[dir, ..., NAME.png]` (ordinary non-hidden directories), or `[".eva", NAME.png]`.
pub(super) fn resolve_project_png_parts(project_folder: &Path, target: &str) -> Option<Vec<String>> {
    if !is_safe_local_project_folder(project_folder) {
        return None;
    }
    if target.is_empty()
        || target.len() > MAX_TARGET_LEN
        || target.trim() != target
        || target.contains('\0')
        || target.chars().any(char::is_control)
        || has_bidi(target)
    {
        return None;
    }
    let lower = target.to_ascii_lowercase();
    if lower.contains("://")
        || lower.starts_with("//")
        || lower.starts_with("\\\\")
        || lower.starts_with("file:")
        || lower.starts_with("data:")
        || lower.starts_with("mailto:")
    {
        return None;
    }

    let target_path = Path::new(target);
    let parts: Vec<String> = if target_path.is_absolute() {
        if target.contains("//")
            || target.ends_with('/')
            || (cfg!(windows) && target.ends_with('\\'))
            || target_path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        {
            return None;
        }
        let rel = match target_path.strip_prefix(project_folder) {
            Ok(rel) => rel,
            Err(_) => {
                let canon = std::fs::canonicalize(project_folder).ok()?;
                target_path.strip_prefix(&canon).ok()?
            }
        };
        let mut out = Vec::new();
        for comp in rel.components() {
            match comp {
                Component::Normal(os) => out.push(os.to_str()?.to_string()),
                _ => return None,
            }
        }
        out
    } else {
        let rel = if let Some(rest) = target.strip_prefix("./") {
            rest
        } else if cfg!(windows) {
            target.strip_prefix(".\\").unwrap_or(target)
        } else {
            target
        };
        if !cfg!(windows) && rel.contains('\\') {
            return None;
        }
        if cfg!(windows) {
            rel.split(['/', '\\']).map(str::to_string).collect()
        } else {
            rel.split('/').map(str::to_string).collect()
        }
    };

    if parts.is_empty() || parts.len() > MAX_PATH_DEPTH {
        return None;
    }
    if parts.len() == 2 && parts[0] == ".eva" {
        return is_safe_png_name(&parts[1]).then_some(parts);
    }
    let (file, dirs) = parts.split_last()?;
    (dirs.iter().all(|dir| is_safe_dir_name(dir)) && is_safe_png_name(file)).then_some(parts)
}

/// Canonical project-relative key (`dir/file.png`) for deduplication and safe display.
pub(crate) fn canonical_project_png_key(project_folder: &Path, target: &str) -> Option<String> {
    Some(resolve_project_png_parts(project_folder, target)?.join("/"))
}

/// Extract a validated project-relative PNG path from an actual successful structured `read_file`
/// completion that loaded a single PNG image. Never inspects prose or labels and ignores attached
/// user uploads or paths outside `project_folder`.
pub(crate) fn trusted_tool_png_target(
    project_folder: &Path,
    tool: &str,
    args: &serde_json::Value,
    output: &eva_harness::ToolOutput,
) -> Option<String> {
    if tool != "read_file"
        || output.is_error
        || output.pictures.len() != 1
        || output.pictures[0].mime != "image/png"
    {
        return None;
    }
    let raw_path = args.get("path").and_then(serde_json::Value::as_str)?;
    let stripped = raw_path
        .strip_prefix("./")
        .or_else(|| if cfg!(windows) { raw_path.strip_prefix(".\\") } else { None })
        .unwrap_or(raw_path);
    if stripped.starts_with(eva_harness::ATTACHED)
        || (cfg!(windows) && stripped.starts_with("attached\\"))
    {
        return None;
    }
    canonical_project_png_key(project_folder, raw_path)
}

/// Observe successful `read_file` PNG completions in local folder interactive mode.
pub(crate) fn tool_image_observer(
    project_folder: PathBuf,
    send: Sender<TurnEvent>,
) -> eva_harness::StepObserver {
    Arc::new(move |tool, args, output| {
        if let Some(target) = trusted_tool_png_target(&project_folder, tool, args, output) {
            let _ = send.send(TurnEvent::ToolImage(target));
        }
    })
}

/// Show one validated local project PNG inline for `/show <path>` in folder mode.
/// Enforces local folder surface, non-remote spot, safe root, control-byte safety, and terminal
/// graphics compatibility without invoking any model, plugin, external viewer, or shell.
pub(crate) fn show_project_png<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    spot: &Spot,
    arg: &str,
    protocol: Option<ImageProtocol>,
    source: &dyn ImageSource,
) -> io::Result<()> {
    if spot.surface != Surface::Local {
        return screen.say("/show works in a folder (eva).", Paint::dim);
    }
    #[cfg(feature = "full")]
    if spot.eva.as_ref().is_some_and(|eva| !is_loopback_url(&eva.base_url())) {
        return screen.say("/show works only in a local folder.", Paint::dim);
    }
    let Some(folder) = spot.folder.as_deref().filter(|folder| is_safe_local_project_folder(folder)) else {
        return screen.say("/show works only in a local folder.", Paint::dim);
    };
    if arg.contains('\0') || arg.chars().any(char::is_control) || has_bidi(arg) {
        return screen.say("Could not show that path. Only safe PNG files inside this folder can be shown.", Paint::dim);
    }
    let target = arg.trim_matches(' ');
    if target.is_empty() {
        return screen.say("Type /show and a project PNG path, for example /show demo-scene/preview.png.", Paint::dim);
    }
    let Some(display) = canonical_project_png_key(folder, target) else {
        return screen.say("Could not show that path. Only safe PNG files inside this folder can be shown.", Paint::dim);
    };
    let Some(protocol) = protocol else {
        return screen.say(
            &format!("Inline images are not active on this terminal (set EVA_INLINE_IMAGES=1 in Kitty, Ghostty, iTerm2, or WezTerm without tmux/SSH). File: {display}"),
            Paint::dim,
        );
    };
    let Some(picture) = source.load(folder, &display) else {
        return screen.say(
            &format!("Could not show {display}: file is missing, too large, not a valid PNG, or not allowed."),
            Paint::dim,
        );
    };
    if !screen.picture(protocol, &picture)? {
        return screen.say(
            &format!("Could not display {display} inline on this terminal (too small or plain mode)."),
            Paint::dim,
        );
    }
    if !screen.at_line_start() {
        screen.print("\n")?;
    }
    Ok(())
}

/// Securely read raw PNG bytes from a validated project path without following symlinks on any
/// component, blocking on special files (such as FIFOs), accepting hardlinks, or exceeding 8 MiB.
pub(super) fn read_project_png(project_folder: &Path, target: &str) -> Option<Vec<u8>> {
    if !is_safe_local_project_folder(project_folder) {
        return None;
    }
    let root_before = project_folder.symlink_metadata().ok()?;
    if !is_local_regular_dir(&root_before) {
        return None;
    }
    let parts = resolve_project_png_parts(project_folder, target)?;
    let (file_name, dirs) = parts.split_last()?;

    let mut dir = Dir::open_ambient_dir(project_folder, cap_std::ambient_authority()).ok()?;
    let root_opened = dir.try_clone().ok()?.into_std_file().metadata().ok()?;
    if !is_local_regular_dir(&root_opened) || !same_dir_identity(&root_before, &root_opened) {
        return None;
    }

    for (idx, segment) in dirs.iter().enumerate() {
        let before = dir.symlink_metadata(segment).ok()?;
        let allow_hidden = idx == 0 && segment == ".eva";
        if !regular_dir(&before, allow_hidden) {
            return None;
        }
        let next = dir.open_dir_nofollow(segment).ok()?;
        let opened = next.try_clone().ok()?.into_std_file().metadata().ok()?;
        if !is_local_regular_dir(&opened) || !same_cap_dir_identity(&before, &opened) {
            return None;
        }
        dir = next;
    }

    let file_before = dir.symlink_metadata(file_name).ok()?;
    if !regular_file(&file_before) || file_before.len() == 0 || file_before.len() > IMAGE_LIMIT {
        return None;
    }

    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        use rustix::fs::OFlags;
        options.custom_flags((OFlags::NONBLOCK | OFlags::NOCTTY).bits() as i32);
    }
    let file = dir.open_with(file_name, &options).ok()?;
    let meta = file.metadata().ok()?;
    if !regular_file(&meta)
        || CapMetadataExt::nlink(&meta) != 1
        || meta.len() == 0
        || meta.len() > IMAGE_LIMIT
    {
        return None;
    }

    let mut bytes = Vec::with_capacity(meta.len().min(IMAGE_LIMIT) as usize);
    file.take(IMAGE_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty()
        || bytes.len() as u64 > IMAGE_LIMIT
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        return None;
    }
    Some(bytes)
}

fn is_safe_segment(seg: &str) -> bool {
    if seg.is_empty() || seg.len() > MAX_NAME_LEN || seg.trim() != seg {
        return false;
    }
    if seg.ends_with('.') || seg.contains("..") {
        return false;
    }
    let mut bytes = seg.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    if !bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
        return false;
    }
    let lower = seg.to_ascii_lowercase();
    let base = lower.split('.').next().unwrap_or("");
    !matches!(base, "con" | "aux" | "prn" | "nul" | "conin$" | "conout$")
        && !((base.starts_with("com") || base.starts_with("lpt"))
            && base.len() == 4
            && base.as_bytes()[3].is_ascii_digit())
}

pub(super) fn is_safe_dir_name(name: &str) -> bool {
    is_safe_segment(name)
}

pub(super) fn is_safe_png_name(name: &str) -> bool {
    if name.len() > MAX_NAME_LEN {
        return false;
    }
    let Some(stem) = name.strip_suffix(".png") else {
        return false;
    };
    is_safe_segment(stem)
}

fn is_safe_local_project_folder(folder: &Path) -> bool {
    if folder.as_os_str().is_empty()
        || !folder.is_absolute()
        || folder.components().any(|c| matches!(c, Component::ParentDir))
    {
        return false;
    }
    if let Some(s) = folder.to_str() {
        if s.starts_with("//") || s.starts_with("\\\\") || s.contains("://") {
            return false;
        }
    }
    #[cfg(windows)]
    {
        if let Some(Component::Prefix(prefix)) = folder.components().next() {
            if matches!(
                prefix.kind(),
                Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) | Prefix::DeviceNS(_)
            ) {
                return false;
            }
        }
    }
    true
}

fn has_bidi(s: &str) -> bool {
    s.contains([
        '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}',
        '\u{2068}', '\u{2069}',
    ])
}

fn is_local_regular_dir(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_SYSTEM) != 0 {
            return false;
        }
    }
    !meta.file_type().is_symlink() && meta.is_dir()
}

fn regular_dir(meta: &cap_std::fs::Metadata, allow_hidden: bool) -> bool {
    #[cfg(windows)]
    {
        use cap_fs_ext::OsMetadataExt;
        let mut banned = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_SYSTEM;
        if !allow_hidden {
            banned |= FILE_ATTRIBUTE_HIDDEN;
        }
        if meta.file_attributes() & banned != 0 {
            return false;
        }
    }
    #[cfg(not(windows))]
    let _ = allow_hidden;
    !meta.is_symlink() && meta.is_dir()
}

fn regular_file(meta: &cap_std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use cap_fs_ext::OsMetadataExt;
        if meta.file_attributes()
            & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_SYSTEM)
            != 0
        {
            return false;
        }
    }
    !meta.is_symlink() && meta.is_file()
}

#[cfg(unix)]
fn same_dir_identity(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_dir_identity(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    true
}

#[cfg(unix)]
fn same_cap_dir_identity(a: &cap_std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    CapMetadataExt::dev(a) == b.dev() && CapMetadataExt::ino(a) == b.ino()
}

#[cfg(not(unix))]
fn same_cap_dir_identity(_: &cap_std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    true
}

/// Valid 1x1 transparent PNG (IHDR + IDAT + IEND) for tests.
#[cfg(test)]
pub(super) const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
    0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
    0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0xfc,
    0xcf, 0xc0, 0x50, 0x0f, 0x00, 0x04, 0x85, 0x01, 0x80, 0x84, 0xa9, 0x8c, 0x21, 0x00, 0x00,
    0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_loader_accepts_only_eva_png_in_conversation_folder() {
        let base = tempfile::tempdir().unwrap();
        // A temporary directory can contain a doubled separator on macOS.
        // Supply a well-formed absolute path to the same folder.
        let root: PathBuf = base.path().components().collect();
        let project = root.join("demo-repo");
        let other = root.join("other-repo");
        std::fs::create_dir_all(project.join(".eva")).unwrap();
        std::fs::create_dir_all(other.join(".eva")).unwrap();
        let png = project.join(".eva").join("chart_1.png");
        std::fs::write(&png, TINY_PNG).unwrap();
        std::fs::write(other.join(".eva").join("chart_1.png"), TINY_PNG).unwrap();

        // Relative, ./ prefix, and exact absolute path to this folder succeed.
        assert_eq!(read_project_png(&project, ".eva/chart_1.png").as_deref(), Some(TINY_PNG));
        assert_eq!(read_project_png(&project, "./.eva/chart_1.png").as_deref(), Some(TINY_PNG));
        assert_eq!(read_project_png(&project, png.to_str().unwrap()).as_deref(), Some(TINY_PNG));
        assert!(LocalImages.load(&project, ".eva/chart_1.png").is_some());

        // Different project folder, relative project root, traversal, URLs, and unsafe names fail.
        let other_abs = other.join(".eva").join("chart_1.png");
        let traversed = format!("{}/.eva/../.eva/chart_1.png", project.display());
        for bad in [
            other_abs.to_str().unwrap(),
            &traversed,
            "../demo-repo/.eva/chart_1.png",
            ".eva/../.eva/chart_1.png",
            ".eva/sub/chart_1.png",
            ".eva/.hidden.png",
            ".eva/a..b.png",
            ".eva/con.png",
            ".eva/com1.png",
            ".eva/chart_1.jpg",
            "chart_1.png",
            "https://example.com/.eva/chart_1.png",
            "file:///home/user/demo-repo/.eva/chart_1.png",
            "data:image/png;base64,iVBORw0KGgo=",
            "//server/share/.eva/chart_1.png",
        ] {
            assert!(read_project_png(&project, bad).is_none(), "must reject {bad:?}");
        }
        assert!(read_project_png(Path::new(""), ".eva/chart_1.png").is_none());
        assert!(read_project_png(Path::new("relative/repo"), ".eva/chart_1.png").is_none());
    }

    #[test]
    fn safe_loader_rejects_oversized_empty_and_non_png_files() {
        let base = tempfile::tempdir().unwrap();
        let project = base.path().join("demo-repo");
        std::fs::create_dir_all(project.join(".eva")).unwrap();

        std::fs::write(project.join(".eva/empty.png"), []).unwrap();
        std::fs::write(project.join(".eva/not_png.png"), b"plain text pretending to be png").unwrap();
        let mut oversized = TINY_PNG.to_vec();
        oversized.resize(IMAGE_LIMIT as usize + 1, 0);
        std::fs::write(project.join(".eva/huge.png"), &oversized).unwrap();

        assert!(read_project_png(&project, ".eva/empty.png").is_none());
        assert!(read_project_png(&project, ".eva/not_png.png").is_none());
        assert!(read_project_png(&project, ".eva/huge.png").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn safe_loader_rejects_symlinks_hardlinks_and_fifos_without_blocking() {
        use std::os::unix::fs::symlink;

        let base = tempfile::tempdir().unwrap();
        let project = base.path().join("demo-repo");
        let outside = base.path().join("outside");
        std::fs::create_dir_all(project.join(".eva")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let secret = outside.join("secret.png");
        std::fs::write(&secret, TINY_PNG).unwrap();

        // Symlinked file inside .eva
        symlink(&secret, project.join(".eva/link.png")).unwrap();
        assert!(read_project_png(&project, ".eva/link.png").is_none());

        // Hardlinked file inside .eva (nlink == 2)
        std::fs::hard_link(&secret, project.join(".eva/hard.png")).unwrap();
        assert!(read_project_png(&project, ".eva/hard.png").is_none());

        // FIFO special file must fail immediately without blocking
        let fifo = project.join(".eva/pipe.png");
        let status = std::process::Command::new("mkfifo").arg(&fifo).status().unwrap();
        assert!(status.success());
        assert!(read_project_png(&project, ".eva/pipe.png").is_none());

        // Symlinked .eva directory
        let proj_sym_eva = base.path().join("sym-eva-repo");
        std::fs::create_dir_all(&proj_sym_eva).unwrap();
        symlink(&outside, proj_sym_eva.join(".eva")).unwrap();
        assert!(read_project_png(&proj_sym_eva, ".eva/secret.png").is_none());

        // Symlinked project root
        let proj_sym_root = base.path().join("sym-root");
        symlink(&project, &proj_sym_root).unwrap();
        std::fs::write(project.join(".eva/real.png"), TINY_PNG).unwrap();
        assert!(read_project_png(&proj_sym_root, ".eva/real.png").is_none());
    }

    #[cfg(feature = "full")]
    #[test]
    fn loopback_url_rejects_remote_hosts() {
        assert!(is_loopback_url("http://127.0.0.1:4310"));
        assert!(is_loopback_url("http://localhost:4310"));
        assert!(is_loopback_url("http://[::1]:4310"));
        assert!(!is_loopback_url("https://example.com:4310"));
        assert!(!is_loopback_url("http://192.0.2.10:4310"));
        assert!(!is_loopback_url("http://localhost.example.com:4310"));
        assert!(!is_loopback_url("file:///home/user/demo-repo"));
        assert!(!is_loopback_url(""));
    }

    #[test]
    fn safe_loader_accepts_ordinary_root_and_nested_project_pngs_and_rejects_unsafe_paths() {
        let base = tempfile::tempdir().unwrap();
        // A temporary directory can contain a doubled separator on macOS.
        // Supply a well-formed absolute path to the same folder.
        let root: PathBuf = base.path().components().collect();
        let project = root.join("demo-repo");
        let nested = project.join("demo-scene");
        let deep_ok = project.join("a/b/c/d/e/f/g");
        let deep_bad = project.join("a/b/c/d/e/f/g/h");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&deep_bad).unwrap();
        std::fs::create_dir_all(project.join(".git")).unwrap();
        std::fs::create_dir_all(project.join(".eva/sub")).unwrap();
        std::fs::create_dir_all(nested.join(".hidden")).unwrap();

        let root_png = project.join("preview.png");
        let nested_png = nested.join("preview.png");
        let deep_ok_png = deep_ok.join("preview.png");
        let deep_bad_png = deep_bad.join("preview.png");
        std::fs::write(&root_png, TINY_PNG).unwrap();
        std::fs::write(&nested_png, TINY_PNG).unwrap();
        std::fs::write(&deep_ok_png, TINY_PNG).unwrap();
        std::fs::write(&deep_bad_png, TINY_PNG).unwrap();
        std::fs::write(project.join(".git/logo.png"), TINY_PNG).unwrap();
        std::fs::write(project.join(".eva/sub/logo.png"), TINY_PNG).unwrap();
        std::fs::write(nested.join(".hidden/preview.png"), TINY_PNG).unwrap();
        std::fs::write(nested.join(".secret.png"), TINY_PNG).unwrap();

        for good in [
            "preview.png",
            "./preview.png",
            root_png.to_str().unwrap(),
            "demo-scene/preview.png",
            "./demo-scene/preview.png",
            nested_png.to_str().unwrap(),
            "a/b/c/d/e/f/g/preview.png",
        ] {
            assert_eq!(read_project_png(&project, good).as_deref(), Some(TINY_PNG), "must accept {good:?}");
        }

        for bad in [
            ".git/logo.png",
            ".eva/sub/logo.png",
            "demo-scene/.hidden/preview.png",
            "demo-scene/.secret.png",
            "a/b/c/d/e/f/g/h/preview.png",
            "con/preview.png",
            "demo-scene/nul.png",
            "demo-scene/lpt1.png",
            "demo-scene//preview.png",
            "demo-scene/./preview.png",
            "demo-scene/../preview.png",
            "demo-scene/preview.png\n",
            "demo-scene/\x1b[31mpreview.png",
            "demo-scene/\u{202e}preview.png",
        ] {
            assert!(read_project_png(&project, bad).is_none(), "must reject {bad:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn safe_loader_rejects_nested_symlinks_and_hardlinks() {
        use std::os::unix::fs::symlink;

        let base = tempfile::tempdir().unwrap();
        let project = base.path().join("demo-repo");
        let outside = base.path().join("outside");
        std::fs::create_dir_all(project.join("demo-scene")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let secret = outside.join("preview.png");
        std::fs::write(&secret, TINY_PNG).unwrap();

        symlink(&outside, project.join("linked-dir")).unwrap();
        assert!(read_project_png(&project, "linked-dir/preview.png").is_none());

        symlink(&secret, project.join("demo-scene/link.png")).unwrap();
        assert!(read_project_png(&project, "demo-scene/link.png").is_none());

        std::fs::hard_link(&secret, project.join("demo-scene/hard.png")).unwrap();
        assert!(read_project_png(&project, "demo-scene/hard.png").is_none());
    }

    #[test]
    fn trusted_tool_png_target_accepts_only_successful_single_png_read_file() {
        let base = tempfile::tempdir().unwrap();
        let project = base.path().join("demo-repo");
        let mut png_out = eva_harness::ToolOutput::ok("[eva: here is the picture]\n", "read demo-scene/preview.png");
        png_out.pictures.push(eva_files::Picture {
            name: "demo-scene/preview.png".into(),
            mime: "image/png",
            bytes: TINY_PNG.to_vec(),
        });

        assert_eq!(
            trusted_tool_png_target(&project, "read_file", &serde_json::json!({"path": "./demo-scene/preview.png"}), &png_out).as_deref(),
            Some("demo-scene/preview.png"),
        );
        assert_eq!(
            trusted_tool_png_target(&project, "read_file", &serde_json::json!({"path": "preview.png"}), &png_out).as_deref(),
            Some("preview.png"),
        );
        assert_eq!(
            trusted_tool_png_target(&project, "read_file", &serde_json::json!({"path": ".eva/chart.png"}), &png_out).as_deref(),
            Some(".eva/chart.png"),
        );

        // Wrong tool, error output, attached upload, non-PNG mime, hidden/outside paths are rejected.
        assert!(trusted_tool_png_target(&project, "run_command", &serde_json::json!({"path": "demo-scene/preview.png"}), &png_out).is_none());
        let mut err_out = png_out.clone();
        err_out.is_error = true;
        assert!(trusted_tool_png_target(&project, "read_file", &serde_json::json!({"path": "demo-scene/preview.png"}), &err_out).is_none());
        assert!(trusted_tool_png_target(&project, "read_file", &serde_json::json!({"path": "attached/preview.png"}), &png_out).is_none());
        assert!(trusted_tool_png_target(&project, "read_file", &serde_json::json!({"path": "../other/preview.png"}), &png_out).is_none());
        assert!(trusted_tool_png_target(&project, "read_file", &serde_json::json!({"path": ".git/preview.png"}), &png_out).is_none());
        let mut jpg_out = eva_harness::ToolOutput::ok("", "");
        jpg_out.pictures.push(eva_files::Picture { name: "demo-scene/preview.png".into(), mime: "image/jpeg", bytes: vec![1, 2] });
        assert!(trusted_tool_png_target(&project, "read_file", &serde_json::json!({"path": "demo-scene/preview.png"}), &jpg_out).is_none());
    }

    fn test_spot(surface: Surface, folder: Option<PathBuf>) -> Spot {
        let (tx, _rx) = std::sync::mpsc::channel();
        let asking = Arc::new(crate::asking_off::LocalAsking::new(std::env::temp_dir(), tx, (false, false)));
        Spot {
            surface,
            #[cfg(feature = "full")]
            eva: None,
            #[cfg(feature = "full")]
            of: crate::chat::commands::eva::Of::Nothing,
            session: None,
            folder,
            asks: crate::chat::commands::shared::Asks::Local(asking),
            modes: crate::chat::commands::shared::Modes::None(""),
            gauges: eva_turns::Gauges::default(),
            plan: Vec::new(),
            #[cfg(feature = "full")]
            page: String::new(),
            #[cfg(feature = "full")]
            history: eva_tui::History::for_folder(&std::env::temp_dir(), "eva-show-img-test"),
        }
    }

    #[test]
    fn show_command_displays_project_png_falls_back_cleanly_and_blocks_unsafe_args_and_surfaces() {
        let base = tempfile::tempdir().unwrap();
        let project = base.path().join("demo-repo");
        std::fs::create_dir_all(project.join("demo-scene")).unwrap();
        std::fs::write(project.join("demo-scene/preview.png"), TINY_PNG).unwrap();
        let spot = test_spot(Surface::Local, Some(project.clone()));

        // Compatible terminal displays PNG inline via existing protocol without raw PNG bytes.
        let (mut screen, paper) = eva_tui::testing::Reader::sit((80, 24), Vec::new());
        screen.set_paint(Paint::basic(true));
        show_project_png(&mut screen, &spot, "demo-scene/preview.png", Some(ImageProtocol::Kitty), &LocalImages).unwrap();
        screen.close().unwrap();
        let raw = paper.text();
        assert!(raw.contains("\x1b_G"), "expected Kitty graphics output: {raw:?}");
        assert!(!raw.as_bytes().windows(4).any(|w| w == b"\x89PNG"));

        // Incompatible terminal prints a useful fallback naming the file.
        let (mut screen, paper) = eva_tui::testing::Reader::sit((80, 24), Vec::new());
        show_project_png(&mut screen, &spot, "demo-scene/preview.png", None, &LocalImages).unwrap();
        screen.close().unwrap();
        let fallback = eva_tui::clean(&paper.text());
        assert!(fallback.contains("demo-scene/preview.png") && fallback.contains("EVA_INLINE_IMAGES=1"), "{fallback}");

        // Control bytes in arguments are rejected safely without echoing them.
        let (mut screen, paper) = eva_tui::testing::Reader::sit((80, 24), Vec::new());
        screen.set_paint(Paint::basic(true));
        show_project_png(&mut screen, &spot, "\x1b[31mdemo-scene/preview.png\x07", Some(ImageProtocol::Kitty), &LocalImages).unwrap();
        screen.close().unwrap();
        let ctrl_out = paper.text();
        assert!(!ctrl_out.contains("\x1b_G") && !ctrl_out.contains('\x07') && !ctrl_out.contains("\x1b[31m"), "{ctrl_out:?}");

        // Non-local surface and network/relative folder spots are refused even when called directly.
        for bad_spot in [
            test_spot(Surface::Chat, Some(project.clone())),
            test_spot(Surface::Work, Some(project.clone())),
            test_spot(Surface::Local, Some(PathBuf::from("//server/share"))),
            test_spot(Surface::Local, Some(PathBuf::from("relative/repo"))),
        ] {
            let (mut screen, paper) = eva_tui::testing::Reader::sit((80, 24), Vec::new());
            screen.set_paint(Paint::basic(true));
            show_project_png(&mut screen, &bad_spot, "demo-scene/preview.png", Some(ImageProtocol::Kitty), &LocalImages).unwrap();
            screen.close().unwrap();
            assert!(!paper.text().contains("\x1b_G"), "must refuse non-local or network spot");
        }
    }

    #[cfg(feature = "full")]
    #[test]
    fn show_command_refuses_remote_daemon_spot() {
        struct RemoteApi;
        impl crate::chat::api::ChatApi for RemoteApi {
            fn base_url(&self) -> String { "https://example.com:4310".into() }
            fn send(&self, _: &str, _: &str, _: &[(&str, &str)], _: Option<&serde_json::Value>) -> Result<(u16, serde_json::Value), crate::chat::api::Refusal> {
                Err(crate::chat::api::Refusal::lost("unused".into()))
            }
            fn stream(&self, _: &str, _: &[(&str, &str)], _: &serde_json::Value) -> Result<crate::chat::api::Stream, crate::chat::api::Refusal> {
                Err(crate::chat::api::Refusal::lost("unused".into()))
            }
        }

        let base = tempfile::tempdir().unwrap();
        let project = base.path().join("demo-repo");
        std::fs::create_dir_all(project.join("demo-scene")).unwrap();
        std::fs::write(project.join("demo-scene/preview.png"), TINY_PNG).unwrap();
        let mut spot = test_spot(Surface::Local, Some(project));
        spot.eva = Some(Arc::new(RemoteApi));

        let (mut screen, paper) = eva_tui::testing::Reader::sit((80, 24), Vec::new());
        screen.set_paint(Paint::basic(true));
        show_project_png(&mut screen, &spot, "demo-scene/preview.png", Some(ImageProtocol::Kitty), &LocalImages).unwrap();
        screen.close().unwrap();
        assert!(!paper.text().contains("\x1b_G"), "remote daemon spot must never display local files");
    }
}

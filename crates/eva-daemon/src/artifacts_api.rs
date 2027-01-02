//! Authenticated safe artifact download & inline Web Chat image delivery (`GET /api/files/artifact`).
//!
//! Security guarantees:
//! - Served strictly behind `require_api_bearer` + `check_cf_access`.
//! - Rejects empty paths, NUL bytes, and `..` traversal before canonicalization.
//! - Canonicalizes via `std::fs::canonicalize` so symlinks escaping allowed roots are refused.
//! - Restricts reads strictly to allowed roots (`<data_dir>/blender-workspace`,
//!   `<data_dir>/artifacts`, `<data_dir>/workspaces`, `<data_dir>/mcp-cache`,
//!   `<data_dir>/uploads`, registered project folders, and `std::env::temp_dir()`).
//! - Rejects dotfiles / hidden directory components and secret filenames.
//! - Enforces a 25 MiB cap (`413 Payload Too Large`), strict MIME allowlist,
//!   `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`, and `Content-Security-Policy: sandbox`
//!   + `Content-Disposition: attachment` for SVG and non-inline attachments.

use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use serde::Deserialize;
use serde_json::json;

use crate::config::EvaConfig;
use crate::db::EvaDb;

/// Maximum artifact size served by `GET /api/files/artifact` (25 MiB).
pub const MAX_ARTIFACT_BYTES: u64 = 25 * 1024 * 1024;

const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];
const ATTACHMENT_EXTENSIONS: &[&str] = &[
    "blend", "glb", "gltf", "obj", "stl", "txt", "md", "json", "csv", "log",
];

/// Validated artifact metadata ready to serve or reference in Web Chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedArtifact {
    pub canonical_path: PathBuf,
    pub display_path: PathBuf,
    pub file_name: String,
    pub mime: &'static str,
    pub is_image: bool,
    pub inline: bool,
    pub svg_sandbox: bool,
    pub size_bytes: u64,
}

/// One delivered artifact (from `send_file`, `eva_send_file`, or turn auto-detection).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveredArtifact {
    pub canonical_path: PathBuf,
    pub artifact_url: String,
    pub caption: String,
    pub is_image: bool,
    pub size_bytes: u64,
}

/// Structured validation refusal mapped cleanly to HTTP status codes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ArtifactError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    fn into_response(self) -> Response {
        (
            self.status,
            [
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            Json(json!({ "error": self.message, "code": self.code })),
        )
            .into_response()
    }
}

/// Strip Windows extended-length `\\?\` prefix so paths serialize cleanly in URLs and JSON.
pub(crate) fn plain_path(p: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return p;
    }
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match s.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => p,
    }
}

/// RFC 3986 percent-encoding for query values.
pub(crate) fn percent_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 3 / 2);
    for b in raw.as_bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(*b as char);
        } else {
            out.push('%');
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

/// Build the authenticated Web Chat artifact URL (`/api/files/artifact?path=<encoded>`).
pub(crate) fn artifact_url_for_path(path: &Path) -> String {
    let clean = plain_path(path.to_path_buf());
    let encoded = percent_encode(&clean.to_string_lossy());
    format!("/api/files/artifact?path={encoded}")
}

/// Sanitize a caption or filename for Markdown link/image alt text (`[...]` / `![...]`).
fn sanitize_markdown_caption(raw: &str, fallback: &str) -> String {
    let clean: String = raw
        .chars()
        .map(|c| match c {
            '\r' | '\n' | '\t' | '[' | ']' => ' ',
            _ => c,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if clean.is_empty() {
        fallback.to_string()
    } else {
        clean.chars().take(160).collect()
    }
}

/// Render an inline Markdown image (`![caption](url)`) or authenticated download link (`[caption](url)`).
pub(crate) fn format_artifact_markdown(art: &DeliveredArtifact) -> String {
    let cap = sanitize_markdown_caption(&art.caption, "attachment");
    if art.is_image {
        format!("![{cap}]({})", art.artifact_url)
    } else {
        format!("[{cap}]({})", art.artifact_url)
    }
}

/// Build a [`DeliveredArtifact`] from a [`ValidatedArtifact`] and optional caption.
pub(crate) fn delivered_from_validated(
    validated: &ValidatedArtifact,
    caption: Option<&str>,
) -> DeliveredArtifact {
    let cap = caption
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&validated.file_name);
    DeliveredArtifact {
        canonical_path: validated.canonical_path.clone(),
        artifact_url: artifact_url_for_path(&validated.display_path),
        caption: sanitize_markdown_caption(cap, &validated.file_name),
        is_image: validated.is_image,
        size_bytes: validated.size_bytes,
    }
}

fn has_raw_traversal(raw: &str) -> bool {
    if raw.split(['/', '\\']).any(|seg| seg == "..") {
        return true;
    }
    Path::new(raw)
        .components()
        .any(|c| matches!(c, Component::ParentDir))
}

pub(crate) fn is_denied_secret_filename(file_name: &str) -> bool {
    let low = file_name.trim().to_ascii_lowercase();
    if low.is_empty() {
        return true;
    }
    if matches!(
        low.as_str(),
        ".env"
            | "secrets.env"
            | "auth.json"
            | "plugin-secrets.json"
            | "credentials.json"
            | "application_default_credentials.json"
    ) {
        return true;
    }
    if low.ends_with(".env")
        || low.ends_with(".pem")
        || low.ends_with(".key")
        || low.ends_with(".p12")
        || low.ends_with(".pfx")
        || low.starts_with("id_rsa")
        || low.starts_with("id_ed25519")
    {
        return true;
    }
    false
}

fn classify_extension(file_name: &str) -> Option<(&'static str, bool, bool, bool)> {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some(("image/png", true, true, false)),
        "jpg" | "jpeg" => Some(("image/jpeg", true, true, false)),
        "webp" => Some(("image/webp", true, true, false)),
        "gif" => Some(("image/gif", true, true, false)),
        "pdf" => Some(("application/pdf", false, true, false)),
        "svg" => Some(("image/svg+xml", false, false, true)),
        other if ATTACHMENT_EXTENSIONS.contains(&other) => {
            Some(("application/octet-stream", false, false, false))
        }
        _ => None,
    }
}

fn sanitize_header_filename(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .to_string();
    if clean.is_empty() || clean == "." || clean == ".." {
        "artifact".to_string()
    } else {
        clean.chars().take(120).collect()
    }
}

/// Collect canonicalized existing allowed artifact roots for `data_dir` and `db`.
pub fn allowed_artifact_roots(data_dir: &Path, db: &EvaDb) -> Vec<PathBuf> {
    let mut candidates = vec![
        data_dir.join("blender-workspace"),
        data_dir.join("artifacts"),
        data_dir.join("workspaces"),
        data_dir.join("mcp-cache"),
        data_dir.join("uploads"),
        std::env::temp_dir(),
    ];
    if let Ok(projects) = crate::projects::list_projects(db) {
        for p in projects {
            let trimmed = p.folder.trim();
            if !trimmed.is_empty() {
                candidates.push(PathBuf::from(trimmed));
            }
        }
    }
    let mut roots = Vec::new();
    let mut seen = BTreeSet::new();
    for dir in candidates {
        if let Ok(canon) = std::fs::canonicalize(&dir) {
            if canon.is_dir() && seen.insert(canon.clone()) {
                roots.push(canon);
            }
        }
    }
    // Sort deepest-first so relative dotfile checks always evaluate against the tightest allowed root.
    roots.sort_by(|a, b| b.components().count().cmp(&a.components().count()));
    roots
}

/// Validate `raw_path` against allowed roots, dotfiles, secret filenames, extension allowlist, and
/// the 25 MiB size limit.
pub fn validate_artifact_path(
    data_dir: &Path,
    db: &EvaDb,
    raw_path: &str,
) -> Result<ValidatedArtifact, ArtifactError> {
    let roots = allowed_artifact_roots(data_dir, db);
    validate_artifact_path_with_roots(raw_path, &roots)
}

/// Publish only the already checked bytes, never the hidden worktree or its parent.
/// A separate private folder keeps identical filenames from different runs independent.
pub(crate) fn stage_job_artifact(db: &EvaDb, name: &str, bytes: &[u8]) -> Option<ValidatedArtifact> {
    stage_artifact(db, "job-", name, bytes)
}

const VISUAL_PREFIX: &str = "visual-";

/// A native renderer writes only to a new private folder, never into a project.
pub(crate) fn stage_visual(db: &EvaDb, file: &eva_visuals::Rendered) -> Option<ValidatedArtifact> {
    stage_artifact(db, VISUAL_PREFIX, file.filename, &file.bytes)
}

fn stage_artifact(db: &EvaDb, prefix: &str, name: &str, bytes: &[u8]) -> Option<ValidatedArtifact> {
    use cap_fs_ext::DirExt;
    use cap_std::fs::{Dir, DirBuilder, OpenOptions};
    use std::io::Write;

    if bytes.len() as u64 > MAX_ARTIFACT_BYTES || name.starts_with('.') || name.contains(['/', '\\', ':'])
        || name.contains(char::is_control) || name.trim() != name || classify_extension(name).is_none()
        || crate::job_files::looks_like_secret_name(name) || crate::job_files::text_holds_secret(bytes)
    {
        return None;
    }
    let data_dir = db.data_dir().canonicalize().ok()?;
    let data = Dir::open_ambient_dir(&data_dir, cap_std::ambient_authority()).ok()?;
    let mut folder = DirBuilder::new();
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use cap_std::fs::{DirBuilderExt, OpenOptionsExt};
        folder.mode(0o700);
        options.mode(0o600);
    }
    if let Err(e) = data.create_dir_with("artifacts", &folder) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return None;
        }
    }
    let root = data.open_dir_nofollow("artifacts").ok()?;
    let id = format!("{prefix}{}", uuid::Uuid::new_v4().simple());
    root.create_dir_with(&id, &folder).ok()?;
    let dir = root.open_dir_nofollow(&id).ok()?;
    let path = data_dir.join("artifacts").join(&id).join(name);
    let result = dir.open_with(name, &options).and_then(|mut file| file.write_all(bytes)).ok()
        .and_then(|()| validate_artifact_path(&data_dir, db, path.to_str()?).ok())
        .filter(|valid| valid.canonical_path == path && valid.size_bytes == bytes.len() as u64);
    if result.is_none() {
        let _ = dir.remove_file(name);
        let _ = root.remove_dir(&id);
    }
    result
}

/// Core validation helper accepting explicit canonicalized `roots` (used directly in unit tests).
pub(crate) fn validate_artifact_path_with_roots(
    raw_path: &str,
    roots: &[PathBuf],
) -> Result<ValidatedArtifact, ArtifactError> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(ArtifactError::new(
            StatusCode::BAD_REQUEST,
            "missing_path",
            "Missing artifact path.",
        ));
    }
    if trimmed.contains('\0') {
        return Err(ArtifactError::new(
            StatusCode::BAD_REQUEST,
            "invalid_path",
            "Artifact path contains an invalid character.",
        ));
    }
    if has_raw_traversal(trimmed) {
        return Err(ArtifactError::new(
            StatusCode::FORBIDDEN,
            "path_traversal",
            "Artifact path must not contain '..' traversal segments.",
        ));
    }

    let canon = std::fs::canonicalize(trimmed).map_err(|_| {
        ArtifactError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "Artifact file was not found.",
        )
    })?;
    if !canon.is_file() {
        return Err(ArtifactError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "Artifact path is not a regular file.",
        ));
    }

    // Find the deepest allowed root containing `canon`.
    let matched_root = roots
        .iter()
        .filter(|root| canon.starts_with(root) && canon != **root)
        .max_by_key(|root| root.components().count())
        .ok_or_else(|| {
            ArtifactError::new(
                StatusCode::FORBIDDEN,
                "outside_allowed_roots",
                "Artifact path is outside allowed Eva folders.",
            )
        })?;

    let rel = canon.strip_prefix(matched_root).map_err(|_| {
        ArtifactError::new(
            StatusCode::FORBIDDEN,
            "outside_allowed_roots",
            "Artifact path is outside allowed Eva folders.",
        )
    })?;

    for comp in rel.components() {
        if let Component::Normal(part) = comp {
            let s = part.to_string_lossy();
            if s.starts_with('.') {
                return Err(ArtifactError::new(
                    StatusCode::FORBIDDEN,
                    "hidden_path",
                    "Hidden files and dot-directories cannot be served as artifacts.",
                ));
            }
        }
    }

    let file_name = canon
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .ok_or_else(|| {
            ArtifactError::new(
                StatusCode::FORBIDDEN,
                "invalid_filename",
                "Artifact filename is invalid.",
            )
        })?;

    if is_denied_secret_filename(&file_name) {
        return Err(ArtifactError::new(
            StatusCode::FORBIDDEN,
            "secret_file_denied",
            "Secret or credential files cannot be served as artifacts.",
        ));
    }

    let Some((mime, is_image, inline, svg_sandbox)) = classify_extension(&file_name) else {
        return Err(ArtifactError::new(
            StatusCode::FORBIDDEN,
            "unsupported_file_type",
            "This file type is not allowed for artifact download.",
        ));
    };

    let meta = std::fs::metadata(&canon).map_err(|_| {
        ArtifactError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "Artifact file could not be inspected.",
        )
    })?;
    let size_bytes = meta.len();
    if size_bytes > MAX_ARTIFACT_BYTES {
        return Err(ArtifactError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "Artifact exceeds the 25 MiB size limit.",
        ));
    }

    let display_path = plain_path(canon.clone());
    Ok(ValidatedArtifact {
        canonical_path: canon,
        display_path,
        file_name,
        mime,
        is_image,
        inline,
        svg_sandbox,
        size_bytes,
    })
}

// ------------------------------------------------------------------------------------------------
// Auto-detection of generated images across chat turns
// ------------------------------------------------------------------------------------------------

fn collect_images_in_dir(
    dir: &Path,
    depth: usize,
    out: &mut HashMap<PathBuf, SystemTime>,
) {
    if depth > 3 || !dir.is_dir() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            // These have an explicit owner turn. A simultaneous chat must never
            // pick one up by comparing the before/after directory listings.
            if depth == 0 && dir.ends_with("artifacts") && name_str.starts_with(VISUAL_PREFIX) {
                continue;
            }
            collect_images_in_dir(&path, depth + 1, out);
        } else if path.is_file() {
            let is_img = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()));
            if is_img {
                if let Ok(canon) = std::fs::canonicalize(&path) {
                    if let Ok(mtime) = entry.metadata().and_then(|m| m.modified()) {
                        out.insert(canon, mtime);
                    }
                }
            }
        }
    }
}

/// Snapshot existing images in `<data_dir>/blender-workspace` and `<data_dir>/artifacts`
/// immediately before a chat turn runs so newly generated renders are detected accurately.
pub(crate) fn snapshot_artifact_images(data_dir: &Path) -> HashMap<PathBuf, SystemTime> {
    let mut snap = HashMap::new();
    for sub in ["blender-workspace", "artifacts"] {
        collect_images_in_dir(&data_dir.join(sub), 0, &mut snap);
    }
    snap
}

fn looks_like_image_path(cand: &str) -> bool {
    let trimmed = cand.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("data:")
        || trimmed.starts_with("/api/files/artifact")
    {
        return false;
    }
    let low = trimmed.to_ascii_lowercase();
    IMAGE_EXTENSIONS
        .iter()
        .any(|ext| low.ends_with(&format!(".{ext}")))
}

fn clean_candidate_token(raw: &str) -> String {
    let mut s = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '<' | '>' | '(' | ')' | '[' | ']'));
    if let Some(rest) = s.strip_prefix("file://") {
        s = rest;
    }
    s = s.trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?'));
    s.trim().to_string()
}

/// Extract candidate image file paths from arbitrary tool outputs or assistant reply text.
pub(crate) fn extract_image_paths_from_text(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();

    let mut push_if_img = |raw: &str| {
        let cleaned = clean_candidate_token(raw);
        if looks_like_image_path(&cleaned) && seen.insert(cleaned.clone()) {
            found.push(cleaned);
        }
    };

    // 1. Check quoted / backticked spans (handles spaces in paths).
    for delim in ['`', '"', '\''] {
        let mut iter = text.split(delim);
        let _ = iter.next(); // skip text before first delimiter
        while let Some(span) = iter.next() {
            if !span.contains('\n') && span.len() <= 512 {
                push_if_img(span);
            }
            let _ = iter.next(); // skip text between closing & next opening delimiter
        }
    }

    // 2. Check whitespace-delimited tokens (handles bare paths).
    for tok in text.split_whitespace() {
        push_if_img(tok);
        if let Some((_, after)) = tok.split_once('=') {
            push_if_img(after);
        }
    }

    found
}

/// Collect all safe inline artifacts for a completed turn:
/// - Explicit `send_file` attachments (images or downloadable files)
/// - Existing safe image paths referenced in tool results or the reply text
/// - Newly created or modified images inside `<data_dir>/blender-workspace` and `<data_dir>/artifacts`
///
/// Deduplicates by canonical path and omits anything already referenced via `/api/files/artifact?path=`
/// inside `reply_text`.
pub(crate) fn collect_unreferenced_turn_artifacts(
    data_dir: &Path,
    db: &EvaDb,
    baseline: &HashMap<PathBuf, SystemTime>,
    extra_texts: &[&str],
    explicit_attachments: &[DeliveredArtifact],
    reply_text: &str,
) -> Vec<DeliveredArtifact> {
    let roots = allowed_artifact_roots(data_dir, db);
    let mut out = Vec::new();
    let mut seen_canon = BTreeSet::new();

    let already_in_reply = |url: &str| reply_text.contains(url);

    // 1. Explicit `send_file` attachments come first (preserving user-supplied captions).
    for art in explicit_attachments {
        if already_in_reply(&art.artifact_url) {
            seen_canon.insert(art.canonical_path.clone());
            continue;
        }
        if seen_canon.insert(art.canonical_path.clone()) {
            out.push(art.clone());
        }
    }

    // 2. Scan tool outputs + reply text for image file paths.
    let mut candidate_paths = Vec::new();
    for text in extra_texts {
        candidate_paths.extend(extract_image_paths_from_text(text));
    }
    candidate_paths.extend(extract_image_paths_from_text(reply_text));

    for cand in candidate_paths {
        if let Ok(valid) = validate_artifact_path_with_roots(&cand, &roots) {
            if !valid.is_image {
                continue;
            }
            let art = delivered_from_validated(&valid, None);
            if already_in_reply(&art.artifact_url) {
                seen_canon.insert(art.canonical_path);
                continue;
            }
            if seen_canon.insert(art.canonical_path.clone()) {
                out.push(art);
            }
        }
    }

    // 3. Scan `<data_dir>/blender-workspace` and `<data_dir>/artifacts` for newly created/modified images.
    let after = snapshot_artifact_images(data_dir);
    let mut fresh: Vec<(SystemTime, PathBuf)> = after
        .into_iter()
        .filter(|(path, mtime)| match baseline.get(path) {
            None => true,
            Some(prev) => mtime > prev,
        })
        .map(|(path, mtime)| (mtime, path))
        .collect();
    fresh.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    for (_, path) in fresh {
        if seen_canon.contains(&path) {
            continue;
        }
        let raw = path.to_string_lossy();
        if let Ok(valid) = validate_artifact_path_with_roots(&raw, &roots) {
            if !valid.is_image {
                continue;
            }
            let art = delivered_from_validated(&valid, None);
            if already_in_reply(&art.artifact_url) {
                seen_canon.insert(art.canonical_path);
                continue;
            }
            if seen_canon.insert(art.canonical_path.clone()) {
                out.push(art);
            }
        }
    }

    out
}

/// Format unreferenced turn artifacts as a Markdown suffix to append to the reply & stream via SSE.
pub(crate) fn format_artifacts_suffix(artifacts: &[DeliveredArtifact]) -> Option<String> {
    if artifacts.is_empty() {
        return None;
    }
    let blocks: Vec<String> = artifacts.iter().map(format_artifact_markdown).collect();
    Some(format!("\n\n{}", blocks.join("\n\n")))
}

// ------------------------------------------------------------------------------------------------
// HTTP Route: GET /api/files/artifact?path=...
// ------------------------------------------------------------------------------------------------

#[derive(Clone)]
struct ArtifactApiState {
    cfg: Arc<EvaConfig>,
    db: EvaDb,
}

#[derive(Debug, Default, Deserialize)]
struct ArtifactQuery {
    #[serde(default)]
    path: String,
}

fn check_owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
    let allowed = &cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers
        .get("cf-access-authenticated-user-email")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "Cloudflare Zero Trust Access header missing or email not allowlisted",
                "code": "forbidden"
            })),
        )
            .into_response())
    }
}

async fn api_get_artifact(
    State(st): State<ArtifactApiState>,
    headers: HeaderMap,
    Query(q): Query<ArtifactQuery>,
) -> Response {
    if let Err(resp) = check_owner(&st.cfg, &headers) {
        return resp;
    }
    let data_dir = st.db.data_dir();
    let db = st.db.clone();
    let raw_path = q.path;
    let res = tokio::task::spawn_blocking(move || {
        let valid = validate_artifact_path(&data_dir, &db, &raw_path)?;
        let bytes = std::fs::read(&valid.canonical_path).map_err(|_| {
            ArtifactError::new(
                StatusCode::NOT_FOUND,
                "not_found",
                "Artifact file could not be read.",
            )
        })?;
        if bytes.len() as u64 > MAX_ARTIFACT_BYTES {
            return Err(ArtifactError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                "Artifact exceeds the 25 MiB size limit.",
            ));
        }
        Ok((valid, bytes))
    })
    .await;

    let (valid, bytes) = match res {
        Ok(Ok(pair)) => pair,
        Ok(Err(err)) => return err.into_response(),
        Err(_) => {
            return ArtifactError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "Reading artifact failed.",
            )
            .into_response();
        }
    };

    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(valid.mime));
    resp_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    if valid.svg_sandbox {
        resp_headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("sandbox"),
        );
    }
    if !valid.inline {
        let safe_name = sanitize_header_filename(&valid.file_name);
        if let Ok(val) = HeaderValue::from_str(&format!("attachment; filename=\"{safe_name}\"")) {
            resp_headers.insert(header::CONTENT_DISPOSITION, val);
        }
    }
    (StatusCode::OK, resp_headers, bytes).into_response()
}

/// Mount `GET /api/files/artifact`.
pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    Router::new()
        .route("/api/files/artifact", get(api_get_artifact))
        .with_state(ArtifactApiState { cfg, db })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_validation_enforces_roots_dotfiles_secrets_extensions_and_size() {
        let dir = std::env::temp_dir().join(format!(
            "eva-artifact-val-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let blender_dir = dir.join("blender-workspace");
        let outside_dir = dir.join("outside");
        let hidden_dir = blender_dir.join(".hidden");
        std::fs::create_dir_all(&hidden_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let png = blender_dir.join("scene.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nfake").unwrap();

        let svg = blender_dir.join("diagram.svg");
        std::fs::write(&svg, b"<svg></svg>").unwrap();

        let blend = blender_dir.join("scene.blend");
        std::fs::write(&blend, b"BLENDER").unwrap();

        let hidden_png = hidden_dir.join("secret.png");
        std::fs::write(&hidden_png, b"\x89PNG").unwrap();

        let auth_json = blender_dir.join("auth.json");
        std::fs::write(&auth_json, b"{}").unwrap();

        let env_file = blender_dir.join("prod.env");
        std::fs::write(&env_file, b"SECRET=1").unwrap();

        let pem_file = blender_dir.join("cert.pem");
        std::fs::write(&pem_file, b"PEM").unwrap();

        let outside_png = outside_dir.join("escape.png");
        std::fs::write(&outside_png, b"\x89PNG").unwrap();

        let roots = vec![std::fs::canonicalize(&blender_dir).unwrap()];

        // Allowed PNG
        let v_png = validate_artifact_path_with_roots(&png.to_string_lossy(), &roots).unwrap();
        assert_eq!(v_png.mime, "image/png");
        assert!(v_png.is_image);
        assert!(v_png.inline);
        assert!(!v_png.svg_sandbox);

        // SVG gets sandbox + attachment
        let v_svg = validate_artifact_path_with_roots(&svg.to_string_lossy(), &roots).unwrap();
        assert_eq!(v_svg.mime, "image/svg+xml");
        assert!(!v_svg.is_image);
        assert!(!v_svg.inline);
        assert!(v_svg.svg_sandbox);

        // .blend gets octet-stream + attachment
        let v_blend = validate_artifact_path_with_roots(&blend.to_string_lossy(), &roots).unwrap();
        assert_eq!(v_blend.mime, "application/octet-stream");
        assert!(!v_blend.inline);

        // Rejections
        assert_eq!(
            validate_artifact_path_with_roots("", &roots).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            validate_artifact_path_with_roots("foo\0bar.png", &roots).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            validate_artifact_path_with_roots(
                &format!("{}/../outside/escape.png", blender_dir.display()),
                &roots
            )
            .unwrap_err()
            .status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            validate_artifact_path_with_roots(&outside_png.to_string_lossy(), &roots)
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            validate_artifact_path_with_roots(&hidden_png.to_string_lossy(), &roots)
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            validate_artifact_path_with_roots(&auth_json.to_string_lossy(), &roots)
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            validate_artifact_path_with_roots(&env_file.to_string_lossy(), &roots)
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            validate_artifact_path_with_roots(&pem_file.to_string_lossy(), &roots)
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );

        // Size cap > 25 MiB -> 413
        let huge = blender_dir.join("huge.png");
        let f = std::fs::File::create(&huge).unwrap();
        f.set_len(MAX_ARTIFACT_BYTES + 1).unwrap();
        assert_eq!(
            validate_artifact_path_with_roots(&huge.to_string_lossy(), &roots)
                .unwrap_err()
                .status,
            StatusCode::PAYLOAD_TOO_LARGE
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_detect_finds_new_and_referenced_images_and_skips_already_linked() {
        let dir = std::env::temp_dir().join(format!(
            "eva-artifact-detect-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let blender_dir = dir.join("blender-workspace");
        std::fs::create_dir_all(&blender_dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();

        let existing = blender_dir.join("old.png");
        std::fs::write(&existing, b"\x89PNG\r\n\x1a\nold").unwrap();
        let baseline = snapshot_artifact_images(&dir);

        let fresh = blender_dir.join("cola_can.png");
        std::fs::write(&fresh, b"\x89PNG\r\n\x1a\nfresh").unwrap();

        let detected = collect_unreferenced_turn_artifacts(
            &dir,
            &db,
            &baseline,
            &[&format!("Rendered image saved to `{}`", fresh.display())],
            &[],
            "Done rendering your scene!",
        );
        assert_eq!(detected.len(), 1);
        assert!(detected[0].is_image);
        assert!(detected[0].artifact_url.starts_with("/api/files/artifact?path="));

        let suffix = format_artifacts_suffix(&detected).unwrap();
        assert!(suffix.contains("![cola_can.png](/api/files/artifact?path="));

        // If reply already contains the artifact URL, it is not duplicated.
        let reply_with_url = format!("Here it is:\n\n{}", format_artifact_markdown(&detected[0]));
        let again = collect_unreferenced_turn_artifacts(
            &dir,
            &db,
            &baseline,
            &[],
            &[],
            &reply_with_url,
        );
        assert!(again.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

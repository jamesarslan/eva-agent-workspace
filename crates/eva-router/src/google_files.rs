//! Reading and validating Google Vertex AI API key files and service account JSON files.
//! Eva stores only the path in `eva.toml`, never copies or prints contents, and warns if others can read it.

use std::env;
use std::fmt;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use ring::digest::{digest, SHA256};
use serde_json::Value;

use crate::google_key::ApiKey;
use crate::types::{Lane, LaneKind};

/// Remove an ambient gcloud credential override when Eva points gcloud at a configured service account file.
pub const GCLOUD_CREDENTIAL_OVERRIDE_ENV: &str = "CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE";

/// Ambient `gcloud` auth override variables cleared on the child process when Eva runs `gcloud`
/// for a configured service account JSON file.
pub const GCLOUD_SERVICE_ACCOUNT_OVERRIDE_ENVS: &[&str] = &[
    GCLOUD_CREDENTIAL_OVERRIDE_ENV,
    "CLOUDSDK_AUTH_ACCESS_TOKEN_FILE",
    "CLOUDSDK_AUTH_IMPERSONATE_SERVICE_ACCOUNT",
];

/// Plain message when `gcloud` is missing for a service account file.
pub const GCLOUD_MISSING_FOR_SERVICE_ACCOUNT: &str =
    "Google's gcloud CLI is not installed, so Eva cannot get a token from this service account file. Install the Google Cloud CLI from https://cloud.google.com/sdk/docs/install, or use an API key instead.";

/// Generic error when `gcloud` fails to mint a token for a configured service account file,
/// without exposing untrusted `gcloud` stderr.
pub const GCLOUD_SERVICE_ACCOUNT_TOKEN_FAILED: &str =
    "Google's gcloud CLI could not get a token from this service account file.";

/// Clear ambient `gcloud` auth override variables on a service-account child `Command`.
pub fn clear_gcloud_service_account_overrides(cmd: &mut std::process::Command) {
    for var in GCLOUD_SERVICE_ACCOUNT_OVERRIDE_ENVS {
        cmd.env_remove(var);
    }
}

const MAX_KEY_FILE_BYTES: u64 = 64 * 1024;
const MAX_SA_FILE_BYTES: u64 = 1024 * 1024;

/// Non-secret metadata read from a Google Cloud service account JSON file.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ServiceAccountMeta {
    /// Optional `project_id` from the JSON, when present and safe for URLs.
    pub project_id: String,
    fingerprint: [u8; 32],
}

impl fmt::Debug for ServiceAccountMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ServiceAccountMeta(..)")
    }
}

/// Current user's home directory, matching `eva-cli` (`HOME` or `USERPROFILE`).
pub fn default_home() -> Option<PathBuf> {
    ["HOME", "USERPROFILE"].into_iter().find_map(|k| env::var_os(k).filter(|v| !v.is_empty())).map(PathBuf::from)
}

/// Strip surrounding whitespace and matching single/double quotes from a pasted path.
pub fn clean_path_text(raw: &str) -> &str {
    let t = raw.trim();
    ['"', '\''].into_iter().find_map(|q| t.strip_prefix(q)?.strip_suffix(q)).map_or(t, str::trim)
}

/// Expand a user-supplied file path (`~`, `~/...`, `~\...`, spaces, Windows drive/UNC paths).
pub fn expand_user_path(raw: &str, home: Option<&Path>) -> PathBuf {
    let cleaned = clean_path_text(raw);
    let Some(home) = home else { return PathBuf::from(cleaned) };
    if cleaned == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = cleaned.strip_prefix("~/").or_else(|| cleaned.strip_prefix("~\\")) {
        let mut out = home.to_path_buf();
        out.extend(rest.split(['/', '\\']).filter(|p| !p.is_empty()));
        return out;
    }
    PathBuf::from(cleaned)
}

/// Whether user input looks like a file path rather than a pasted API key.
pub fn looks_like_path(raw: &str) -> bool {
    let c = clean_path_text(raw);
    if c.is_empty() {
        return false;
    }
    let has_ext = [".json", ".key", ".txt", ".pem"]
        .iter()
        .any(|e| c.len() >= e.len() && c.as_bytes()[c.len() - e.len()..].eq_ignore_ascii_case(e.as_bytes()));
    c == "~" || c.contains(['/', '\\']) || has_ext || expand_user_path(c, default_home().as_deref()).is_file()
}

/// Expand `~` on a `Path` only when it starts with `~` (preserving resolved paths and literal quotes).
pub fn expand_path_if_tilde(path: &Path, home: Option<&Path>) -> PathBuf {
    match path.to_str() {
        Some(s) if s == "~" || s.starts_with("~/") || s.starts_with("~\\") => expand_user_path(s, home),
        _ => path.to_path_buf(),
    }
}

fn clean_file_path(raw_path: &str, home: Option<&Path>, what: &str) -> Result<PathBuf, String> {
    let cleaned = clean_path_text(raw_path);
    if cleaned.bytes().any(|b| matches!(b, 0 | b'\r' | b'\n')) {
        return Err(format!("Enter a single-line path to the {what}."));
    }
    Ok(expand_user_path(cleaned, home))
}

/// Read a non-empty regular UTF-8 file with a hard byte bound (stat before open, fstat after, bounded read).
fn read_bounded_regular_file(path: &Path, max_bytes: u64, what: &str) -> Result<String, String> {
    if path.as_os_str().is_empty() {
        return Err(format!("Enter the path to the {what}."));
    }
    let io_err = |e: std::io::Error| match e.kind() {
        ErrorKind::NotFound => format!("The {what} was not found."),
        ErrorKind::PermissionDenied => format!("Eva cannot read the {what} (permission denied)."),
        _ => format!("Could not open the {what}."),
    };
    let check_meta = |m: &fs::Metadata| {
        if m.is_dir() { Err("That path is a folder, not a regular file.".into()) }
        else if !m.is_file() { Err("That path is not a regular file.".into()) }
        else if m.len() > max_bytes { Err(format!("That file is too large for the {what}.")) }
        else { Ok(()) }
    };
    check_meta(&fs::metadata(path).map_err(&io_err)?)?;
    let file = fs::File::open(path).map_err(&io_err)?;
    let fmeta = file.metadata().map_err(&io_err)?;
    check_meta(&fmeta)?;
    let mut buf = Vec::with_capacity(fmeta.len() as usize);
    file.take(max_bytes + 1).read_to_end(&mut buf).map_err(|e| {
        if e.kind() == ErrorKind::PermissionDenied { io_err(e) } else { format!("The {what} could not be read as plain text.") }
    })?;
    if buf.len() as u64 > max_bytes {
        return Err(format!("That file is too large for the {what}."));
    }
    let text = String::from_utf8(buf).map_err(|_| format!("The {what} could not be read as plain text."))?;
    if text.trim_start_matches('\u{feff}').trim().is_empty() {
        return Err(format!("The {what} is empty."));
    }
    Ok(text)
}

/// Read a one-line Vertex API key from an already-resolved `Path`. Never includes file contents in errors.
pub fn read_api_key_at_path(path: &Path, home: Option<&Path>) -> Result<ApiKey, String> {
    let text = read_bounded_regular_file(&expand_path_if_tilde(path, home), MAX_KEY_FILE_BYTES, "API key file")?;
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.starts_with('{') {
        return Err("That file looks like JSON, not a one-line API key. Use Service account file for a service account JSON.".into());
    }
    let mut lines = trimmed.lines().map(str::trim).filter(|l| !l.is_empty());
    let (Some(first), None) = (lines.next(), lines.next()) else {
        return Err("The API key file must have only one line with the API key.".into());
    };
    if !first.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("The API key file holds characters that cannot be sent as a key.".into());
    }
    Ok(ApiKey::new(first))
}

/// Read a one-line Vertex API key from `raw_path`. Never includes file contents in errors.
pub fn read_api_key_file(raw_path: &str, home: Option<&Path>) -> Result<ApiKey, String> {
    read_api_key_at_path(&clean_file_path(raw_path, home, "API key file")?, None)
}

fn is_google_token_uri(uri: &str) -> bool {
    matches!(uri, "https://oauth2.googleapis.com/token" | "https://accounts.google.com/o/oauth2/token")
}

/// Validate a Google Cloud service account JSON file at an already-resolved `Path`.
/// Never includes file contents or identifiers in errors.
pub fn inspect_service_account_at_path(path: &Path, home: Option<&Path>) -> Result<ServiceAccountMeta, String> {
    let text = read_bounded_regular_file(&expand_path_if_tilde(path, home), MAX_SA_FILE_BYTES, "Google service account file")?;
    let val: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| "That file is not valid JSON. Choose a Google Cloud service account JSON file.")?;
    if val.get("type").and_then(Value::as_str) != Some("service_account") {
        return Err("That JSON file is not a Google service account (expected \"type\": \"service_account\").".into());
    }
    if val.get("token_uri").is_some_and(|u| !u.as_str().is_some_and(is_google_token_uri)) {
        return Err("That service account file uses a non-Google token endpoint.".into());
    }
    let project_id = val.get("project_id").and_then(Value::as_str).map(str::trim)
        .filter(|id| !id.is_empty() && !id.contains("..") && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':')))
        .unwrap_or_default().to_string();
    let mut fingerprint = [0u8; 32];
    fingerprint.copy_from_slice(digest(&SHA256, text.as_bytes()).as_ref());
    Ok(ServiceAccountMeta { project_id, fingerprint })
}

/// Validate a Google Cloud service account JSON file (`"type": "service_account"`).
pub fn inspect_service_account_file(raw_path: &str, home: Option<&Path>) -> Result<ServiceAccountMeta, String> {
    inspect_service_account_at_path(&clean_file_path(raw_path, home, "service account JSON file")?, None)
}

/// Return a one-line warning if other users on this computer can read `path`.
pub fn file_too_open_warning(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        (mode & 0o077 != 0).then(|| {
            let what = if mode & 0o044 != 0 { "can read" } else { "have access to" };
            format!("Warning: other users {what} this file (mode {mode:04o}); run chmod 600 to keep it private.")
        })
    }
    #[cfg(windows)]
    {
        use crate::env::{CommandRunner, StdCommandRunner};
        let out = StdCommandRunner.run("icacls", &[path.to_str()?], None, std::time::Duration::from_secs(5)).ok()?;
        (out.success && windows_acl_readable_by_others(&out.stdout)).then(|| {
            "Warning: other users can read this file (Windows rights); restrict it in Properties -> Security or with icacls.".into()
        })
    }
    #[cfg(not(any(unix, windows)))]
    { None }
}

/// Parse `icacls` output to check whether broad non-owner groups have allow-read rights on the file.
pub fn windows_acl_readable_by_others(icacls_output: &str) -> bool {
    const BROAD: &[&str] = &[
        "everyone:", "builtin\\users:", "users:", "nt authority\\authenticated users:",
        "authenticated users:", "builtin\\guests:", "guests:",
        "s-1-1-0:", "s-1-5-11:", "s-1-5-32-545:", "s-1-5-32-546:",
    ];
    icacls_output.lines().any(|line| {
        let low = line.to_ascii_lowercase();
        let Some(rights) = BROAD.iter().find_map(|&pat| {
            low.match_indices(pat).find_map(|(i, _)| {
                (i == 0 || low.as_bytes()[i - 1].is_ascii_whitespace()).then_some(&low[i + pat.len()..])
            })
        }) else {
            return false;
        };
        let (mut deny, mut read) = (false, false);
        for tok in rights.split('(').skip(1).map_while(|g| g.split_once(')').map(|(s, _)| s)).flat_map(|s| s.split(',').map(str::trim)) {
            deny |= matches!(tok, "deny" | "n");
            read |= matches!(tok, "r" | "rx" | "m" | "f" | "gr" | "ga" | "rd");
        }
        !deny && read
    })
}

/// Put Vertex lanes with a lasting credential ahead of bare Google Cloud sign-in lanes,
/// keeping non-Vertex lanes at their exact positions.
pub fn prefer_lasting_google_lanes(lanes: &mut [Lane]) {
    let mut write = 0;
    for read in 0..lanes.len() {
        if !lanes[read].kind.has_lasting_google_auth() {
            continue;
        }
        while write < read && !matches!(lanes[write].kind, LaneKind::Vertex { .. }) {
            write += 1;
        }
        let mut dst = read;
        for prev in (write..read).rev() {
            if matches!(lanes[prev].kind, LaneKind::Vertex { .. }) {
                lanes.swap(prev, dst);
                dst = prev;
            }
        }
        write += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "eva-router-google-files-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn expands_tilde_spaces_quotes_and_windows_paths() {
        let home = Path::new("/home/user");
        assert_eq!(expand_user_path("~/my keys/google key.txt", Some(home)), PathBuf::from("/home/user/my keys/google key.txt"));
        assert_eq!(expand_user_path("\"~/my keys/sa.json\"", Some(home)), PathBuf::from("/home/user/my keys/sa.json"));
        assert_eq!(expand_user_path(r"~\keys\vertex key.txt", Some(home)), PathBuf::from("/home/user/keys/vertex key.txt"));
        assert_eq!(expand_user_path(r"C:\Users\user\my keys\sa.json", Some(home)), PathBuf::from(r"C:\Users\user\my keys\sa.json"));
        assert!(looks_like_path(r"C:\Users\user\keys\sa.json"));
        assert!(looks_like_path("~/keys/vertex.key"));
        assert!(looks_like_path("/opt/keys/my key.txt"));
        assert!(!looks_like_path("AIzaSyDemoNotAPath1234567890"));
    }

    #[test]
    fn validates_key_and_service_account_files_without_leaking_content() {
        let dir = Scratch::new();
        let key_path = dir.path().join("my key.txt");
        let secret = "made-up-vertex-secret-99999";
        fs::write(&key_path, format!("{secret}\n")).unwrap();
        let key = read_api_key_file(key_path.to_str().unwrap(), None).unwrap();
        assert_eq!(key.expose(), secret);

        // Multi-line file rejected without content or path in error.
        let multi = dir.path().join("multi.txt");
        fs::write(&multi, format!("{secret}\nsecond-line-secret\n")).unwrap();
        let err = read_api_key_file(multi.to_str().unwrap(), None).unwrap_err();
        assert!(
            !err.contains(secret) && !err.contains("second-line-secret") && !err.contains("multi.txt"),
            "{err}"
        );

        // JSON given to key reader rejected cleanly without content, project, or path.
        let sa_path = dir.path().join("service account.json");
        let sa_email = "demo-sa@demo-proj.iam.gserviceaccount.com";
        fs::write(
            &sa_path,
            format!(r#"{{"type":"service_account","project_id":"demo-proj","client_email":"{sa_email}","token_uri":"https://oauth2.googleapis.com/token"}}"#),
        )
        .unwrap();
        let err = read_api_key_file(sa_path.to_str().unwrap(), None).unwrap_err();
        assert!(
            err.contains("Service account")
                && !err.contains(sa_email)
                && !err.contains("demo-proj")
                && !err.contains("service account.json"),
            "{err}"
        );

        // Valid service account JSON extracts project_id (both official Google token endpoints and omitted token_uri).
        let meta = inspect_service_account_file(sa_path.to_str().unwrap(), None).unwrap();
        assert_eq!(meta.project_id, "demo-proj");
        let legacy_sa = dir.path().join("legacy-sa.json");
        fs::write(&legacy_sa, r#"{"type":"service_account","project_id":"demo-legacy","token_uri":"https://accounts.google.com/o/oauth2/token"}"#).unwrap();
        assert_eq!(inspect_service_account_file(legacy_sa.to_str().unwrap(), None).unwrap().project_id, "demo-legacy");

        // Non-Google or malformed token_uri rejected without leaking URL, project, email, or path.
        let bad_uri_sa = dir.path().join("bad-uri.json");
        for bad_uri in [
            r#""https://example.com/token""#,
            r#""http://oauth2.googleapis.com/token""#,
            r#""https://oauth2.googleapis.com.example.com/token""#,
            r#""https://oauth2.googleapis.com@example.com/token""#,
            r#""https://oauth2.googleapis.com/token?next=https://example.com""#,
            r#""""#,
            "null",
            "123",
        ] {
            fs::write(
                &bad_uri_sa,
                format!(r#"{{"type":"service_account","project_id":"demo-hidden","client_email":"{sa_email}","token_uri":{bad_uri}}}"#),
            )
            .unwrap();
            let err = inspect_service_account_file(bad_uri_sa.to_str().unwrap(), None).unwrap_err();
            assert!(
                err.contains("token endpoint")
                    && !err.contains("example.com")
                    && !err.contains("oauth2.googleapis.com")
                    && !err.contains("demo-hidden")
                    && !err.contains(sa_email)
                    && !err.contains("bad-uri.json"),
                "bad_uri={bad_uri} err={err}"
            );
        }

        // Wrong JSON type rejected even when token_uri is Google's, without leaking identifiers or path.
        let bad_sa = dir.path().join("adc.json");
        fs::write(&bad_sa, r#"{"type":"authorized_user","client_id":"demo-client-id","token_uri":"https://oauth2.googleapis.com/token"}"#).unwrap();
        let err = inspect_service_account_file(bad_sa.to_str().unwrap(), None).unwrap_err();
        assert!(
            err.contains("service_account")
                && !err.contains("demo-client-id")
                && !err.contains("adc.json"),
            "{err}"
        );

        // Missing file rejected cleanly without leaking path.
        let gone = dir.path().join("gone.key");
        let gone_key_err = read_api_key_file(gone.to_str().unwrap(), None).unwrap_err();
        let gone_sa_err = inspect_service_account_file(gone.to_str().unwrap(), None).unwrap_err();
        assert!(gone_key_err.contains("not found") && !gone_key_err.contains("gone.key"), "{gone_key_err}");
        assert!(gone_sa_err.contains("not found") && !gone_sa_err.contains("gone.key"), "{gone_sa_err}");

        // Empty and whitespace-only files rejected promptly for both key and service account.
        let empty = dir.path().join("empty.txt");
        fs::write(&empty, "").unwrap();
        assert!(read_api_key_file(empty.to_str().unwrap(), None).unwrap_err().contains("empty"));
        assert!(inspect_service_account_file(empty.to_str().unwrap(), None).unwrap_err().contains("empty"));
        fs::write(&empty, "\u{feff}  \n\t ").unwrap();
        assert!(read_api_key_file(empty.to_str().unwrap(), None).unwrap_err().contains("empty"));
        assert!(inspect_service_account_file(empty.to_str().unwrap(), None).unwrap_err().contains("empty"));

        // UTF-8 BOM on valid service account JSON is accepted.
        let bom_sa = dir.path().join("bom-sa.json");
        fs::write(&bom_sa, "\u{feff}{\"type\":\"service_account\",\"project_id\":\"demo-bom\"}").unwrap();
        assert_eq!(inspect_service_account_file(bom_sa.to_str().unwrap(), None).unwrap().project_id, "demo-bom");
    }

    #[test]
    fn service_account_meta_distinguishes_replaced_bytes_and_hides_fingerprint() {
        let dir = Scratch::new();
        let sa = dir.path().join("sa.json");
        let body_a = r#"{"type":"service_account","project_id":"demo-proj","client_email":"sa-a@example.com","private_key_id":"key-a"}"#;
        let body_b = r#"{"type":"service_account","project_id":"demo-proj","client_email":"sa-b@example.com","private_key_id":"key-b"}"#;
        fs::write(&sa, body_a).unwrap();
        let meta_a1 = inspect_service_account_at_path(&sa, None).unwrap();
        let meta_a2 = inspect_service_account_at_path(&sa, None).unwrap();
        assert_eq!(meta_a1, meta_a2);
        assert_eq!(format!("{meta_a1:?}"), "ServiceAccountMeta(..)");
        assert!(!format!("{meta_a1:#?}").contains("fingerprint"));

        fs::write(&sa, body_b).unwrap();
        let meta_b = inspect_service_account_at_path(&sa, None).unwrap();
        assert_eq!(meta_b.project_id, "demo-proj");
        assert_ne!(meta_a1, meta_b);
        assert_eq!(format!("{meta_b:?}"), format!("{meta_a1:?}"));
    }

    #[test]
    fn prefer_lasting_google_lanes_keeps_non_vertex_slots_and_relative_order() {
        let mk = |id: &str, kind: LaneKind| Lane {
            id: id.into(),
            label: id.into(),
            enabled: true,
            kind,
            purposes: Vec::new(),
            limits: Default::default(),
            read_only: false,
        };
        let vertex = |api_key: Option<ApiKey>, credentials_file: Option<PathBuf>| LaneKind::Vertex {
            project_id: "demo-proj".into(),
            location: "global".into(),
            model: "gemini-demo".into(),
            fast_model: String::new(),
            api_key,
            credentials_file,
        };
        let openai = || LaneKind::OpenAi {
            base_url: "http://127.0.0.1:8080/v1".into(),
            model: "local".into(),
            api_key: String::new(),
            service: String::new(),
        };
        let mut lanes = vec![
            mk("o1", openai()),
            mk("adc1", vertex(None, None)),
            mk("o2", openai()),
            mk("key1", vertex(Some(ApiKey::new("demo")), None)),
            mk("adc2", vertex(None, None)),
            mk("o3", openai()),
            mk("sa1", vertex(None, Some(PathBuf::from("/tmp/sa.json")))),
        ];
        prefer_lasting_google_lanes(&mut lanes);
        let ids: Vec<&str> = lanes.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, vec!["o1", "key1", "o2", "sa1", "adc1", "o3", "adc2"]);
    }

    #[test]
    fn detects_windows_and_unix_open_permissions() {
        assert!(windows_acl_readable_by_others("C:\\keys\\sa.json BUILTIN\\Users:(I)(RX)\n"));
        assert!(windows_acl_readable_by_others("C:\\keys\\sa.json Everyone:(R)\n"));
        // (D) is Delete (allow), NOT Deny; comma-separated rights and SIDs must also be caught.
        assert!(windows_acl_readable_by_others("C:\\keys\\sa.json Everyone:(D)(R)\n"));
        assert!(windows_acl_readable_by_others("C:\\keys\\sa.json BUILTIN\\Users:(I)(R,W,D)\n"));
        assert!(windows_acl_readable_by_others("C:\\keys\\sa.json Everyone:(RD,RA)\n"));
        assert!(windows_acl_readable_by_others("C:\\keys\\sa.json S-1-1-0:(R)\n"));
        // Explicit DENY / No-access ACEs and non-broad account names ending in "users" must not warn.
        assert!(!windows_acl_readable_by_others("C:\\keys\\sa.json Everyone:(DENY)(R)\n"));
        assert!(!windows_acl_readable_by_others("C:\\keys\\sa.json BUILTIN\\Users:(N)\n"));
        assert!(!windows_acl_readable_by_others("C:\\keys\\sa.json DESKTOP\\myusers:(F)\n"));
        assert!(!windows_acl_readable_by_others("C:\\keys\\sa.json DESKTOP\\user:(F)\n NT AUTHORITY\\SYSTEM:(F)\n"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = Scratch::new();
            let path = dir.path().join("open.key");
            fs::write(&path, "demo-key\n").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            let dir_str = dir.path().to_string_lossy();
            let warn = file_too_open_warning(&path).expect("0644 should warn");
            assert!(
                warn.contains("0644")
                    && warn.contains("can read")
                    && warn.contains("chmod 600")
                    && !warn.contains("open.key")
                    && !warn.contains(dir_str.as_ref()),
                "{warn}"
            );
            fs::set_permissions(&path, fs::Permissions::from_mode(0o620)).unwrap();
            let warn_w = file_too_open_warning(&path).expect("0620 should warn");
            assert!(
                warn_w.contains("0620")
                    && warn_w.contains("have access")
                    && warn_w.contains("chmod 600")
                    && !warn_w.contains("open.key")
                    && !warn_w.contains(dir_str.as_ref()),
                "{warn_w}"
            );
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(file_too_open_warning(&path).is_none());
            // Directories must not warn.
            assert!(file_too_open_warning(dir.path()).is_none());
        }
    }

    #[test]
    fn rejects_non_files_oversized_files_control_chars_and_unreadable_files_cleanly() {
        let dir = Scratch::new();

        // Directory gives folder error, never leaks anything.
        let dir_err = read_api_key_file(dir.path().to_str().unwrap(), None).unwrap_err();
        assert!(dir_err.contains("folder"), "{dir_err}");
        let sa_dir_err = inspect_service_account_file(dir.path().to_str().unwrap(), None).unwrap_err();
        assert!(sa_dir_err.contains("folder"), "{sa_dir_err}");

        // Control chars in path rejected.
        assert!(read_api_key_file("a\nb.key", None).is_err());
        assert!(inspect_service_account_file("a\nb.json", None).is_err());

        // Oversized key file (>64 KiB) rejected before parsing.
        let big_key = dir.path().join("big.key");
        fs::write(&big_key, vec![b'A'; (MAX_KEY_FILE_BYTES as usize) + 16]).unwrap();
        let big_err = read_api_key_file(big_key.to_str().unwrap(), None).unwrap_err();
        assert!(big_err.contains("too large") && !big_err.contains("AAAA"), "{big_err}");

        // Oversized SA file (>1 MiB) rejected.
        let big_sa = dir.path().join("big.json");
        fs::write(&big_sa, vec![b' '; (MAX_SA_FILE_BYTES as usize) + 16]).unwrap();
        let big_sa_err = inspect_service_account_file(big_sa.to_str().unwrap(), None).unwrap_err();
        assert!(big_sa_err.contains("too large"), "{big_sa_err}");

        #[cfg(unix)]
        {
            // Non-regular file (FIFO) rejected accurately as non-regular, never opened/blocked.
            let fifo = dir.path().join("named.pipe");
            let status = std::process::Command::new("mkfifo").arg(&fifo).status();
            if status.is_ok_and(|s| s.success()) {
                let err = read_api_key_file(fifo.to_str().unwrap(), None).unwrap_err();
                assert!(err.contains("not a regular file"), "{err}");
                let sa_err = inspect_service_account_file(fifo.to_str().unwrap(), None).unwrap_err();
                assert!(sa_err.contains("not a regular file"), "{sa_err}");
            }

            // /dev/null is a character device, not a regular file.
            let dev_err = read_api_key_file("/dev/null", None).unwrap_err();
            assert!(dev_err.contains("not a regular file"), "{dev_err}");

            // Unreadable file (0000) reports permission denied (when not running as root).
            use std::os::unix::fs::PermissionsExt;
            let secret = "unreadable-secret-112233";
            let locked = dir.path().join("locked.key");
            fs::write(&locked, format!("{secret}\n")).unwrap();
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
            let res = read_api_key_file(locked.to_str().unwrap(), None);
            let _ = fs::set_permissions(&locked, fs::Permissions::from_mode(0o600));
            if let Err(err) = res {
                assert!(err.contains("permission denied") && !err.contains(secret), "{err}");
            }
        }
    }
}

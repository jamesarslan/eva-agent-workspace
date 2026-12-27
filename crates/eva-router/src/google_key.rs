//! The API key of a Google lane: where it may go, and what Google's refusals mean.
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Clone, PartialEq, Eq)]
enum ApiKeyInner {
    Value(String),
    File(PathBuf),
}

/// The key of a lane. `Debug` never shows it, and nothing writes it anywhere.
/// When backed by a file, the content is read only when needed.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(ApiKeyInner);

impl Default for ApiKey {
    fn default() -> Self {
        Self(ApiKeyInner::Value(String::new()))
    }
}

impl ApiKey {
    pub fn new(key: impl AsRef<str>) -> Self {
        Self(ApiKeyInner::Value(key.as_ref().trim().to_string()))
    }

    /// A key kept in a file on disk; read on demand and never copied into config.
    pub fn from_file(path: impl Into<PathBuf>) -> Self {
        Self(ApiKeyInner::File(path.into()))
    }

    /// The file path when this key is read on demand from disk.
    pub fn file_path(&self) -> Option<&Path> {
        match &self.0 {
            ApiKeyInner::File(path) => Some(path.as_path()),
            ApiKeyInner::Value(_) => None,
        }
    }

    /// Read the key value for a request (from disk when backed by a file).
    pub fn read(&self) -> Result<String, String> {
        match &self.0 {
            ApiKeyInner::Value(val) if val.is_empty() => Err(GOOGLE_KEY_MISSING.to_string()),
            ApiKeyInner::Value(val) => Ok(val.clone()),
            ApiKeyInner::File(path) => crate::google_files::read_api_key_at_path(
                path,
                crate::google_files::default_home().as_deref(),
            )
            .map(|k| match k.0 {
                ApiKeyInner::Value(val) => val,
                ApiKeyInner::File(_) => String::new(),
            }),
        }
    }

    /// The key itself, only for the header of a request (empty for file-backed keys; use `read`).
    pub fn expose(&self) -> &str {
        match &self.0 {
            ApiKeyInner::Value(val) => val,
            ApiKeyInner::File(_) => "",
        }
    }

    pub fn is_empty(&self) -> bool {
        match &self.0 {
            ApiKeyInner::Value(val) => val.is_empty(),
            ApiKeyInner::File(path) => path.as_os_str().is_empty(),
        }
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            ApiKeyInner::Value(v) if v.is_empty() => f.write_str("ApiKey(missing)"),
            ApiKeyInner::Value(_) => f.write_str("ApiKey(hidden)"),
            ApiKeyInner::File(_) => f.write_str("ApiKey(file)"),
        }
    }
}

/// The only header that Google takes such a key in.
pub const GOOGLE_KEY_HEADER: &str = "x-goog-api-key";

pub const GOOGLE_KEY_REFUSED: &str =
    "Google refused the API key of this model. Check the key in the Google Cloud console. Then give Eva a new key, change its key variable, or remove this model. In Models, choose Manage on Google Vertex for that. In a terminal, eva lanes shows how.";
pub const GOOGLE_KEY_NOT_ALLOWED: &str =
    "Google does not let this API key use this model. Check in the Google Cloud console that the key may use the Vertex AI API and that billing is on.";
pub const GOOGLE_MODEL_NOT_GIVEN: &str =
    "Google does not offer this model to this API key, or there is no model with this name. Choose another model.";
pub const GOOGLE_KEY_MISSING: &str =
    "Eva does not have the API key of this model. If the credential vault is locked, unlock it and check again. Otherwise give Eva the key again, or set its key variable.";

/// What an answer of Google says about the key, if it is about the key. Google sends 400 for a key
/// that does not exist or has run out.
pub fn google_key_problem(status: u16, body: &str) -> Option<&'static str> {
    let low = body.to_ascii_lowercase();
    let about_the_key = ["api_key_invalid", "api key not valid", "api key expired"].iter().any(|sign| low.contains(sign));
    match status {
        400 | 403 if about_the_key => Some(GOOGLE_KEY_REFUSED),
        401 => Some(GOOGLE_KEY_REFUSED),
        403 => Some(GOOGLE_KEY_NOT_ALLOWED),
        // Google says the same for a model that is not there and for one that it keeps from an account.
        404 if low.contains("does not have access") => Some(GOOGLE_MODEL_NOT_GIVEN),
        _ => None,
    }
}

/// Google's address for a request with a key, and the path up to the model. Without a project the
/// key itself says who pays, and Google then has only one address.
pub fn google_key_place(project: &str, location: &str) -> Result<(String, String), &'static str> {
    let (project, location) = (project.trim(), location.trim());
    let location = if location.is_empty() { "global" } else { location };
    let plain = |text: &str| text.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !plain(location) {
        return Err("location contains invalid URL characters.");
    }
    if project.is_empty() {
        return match location {
            "global" => Ok(("https://aiplatform.googleapis.com".into(), "publishers/google".into())),
            _ => Err("With an API key, a region needs a project as well. Add project_id to this model, or leave out its location."),
        };
    }
    // An older project name can carry its domain, as in example.com:demo.
    if !project.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':')) {
        return Err("project contains invalid URL characters.");
    }
    let host = match location {
        "global" => "https://aiplatform.googleapis.com".into(),
        region => format!("https://{region}-aiplatform.googleapis.com"),
    };
    Ok((host, format!("projects/{project}/locations/{location}/publishers/google")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_never_shows_in_debug_output_or_json_of_a_lane() {
        let kind = crate::LaneKind::Vertex {
            project_id: String::new(),
            location: "global".into(),
            model: "gemini-demo".into(),
            fast_model: String::new(),
            api_key: Some(ApiKey::new(" demo-google-key \n")),
            credentials_file: None,
        };
        for text in [format!("{kind:?}"), format!("{kind:#?}"), serde_json::to_string(&kind).unwrap()] {
            assert!(!text.contains("demo-google-key"), "{text}");
        }
        let crate::LaneKind::Vertex { api_key: Some(key), .. } = kind else { panic!() };
        assert_eq!(key.expose(), "demo-google-key");
    }

    #[test]
    fn a_key_goes_only_to_googles_own_address() {
        assert_eq!(
            google_key_place("", "").unwrap(),
            ("https://aiplatform.googleapis.com".to_string(), "publishers/google".to_string())
        );
        let (host, path) = google_key_place("demo-project", "europe-west4").unwrap();
        assert_eq!(host, "https://europe-west4-aiplatform.googleapis.com");
        assert_eq!(path, "projects/demo-project/locations/europe-west4/publishers/google");
        assert!(google_key_place("", "europe-west4").unwrap_err().contains("project"));
        for bad in ["example.com\\", "example.com/", "a@b", "a b", "example.com#", "example.com:443", "a?b"] {
            assert!(google_key_place("demo-project", bad).is_err(), "{bad}");
        }
        assert!(google_key_place("demo/../other", "global").is_err());
    }

    #[test]
    fn refusals_of_the_key_are_told_from_other_errors() {
        let invalid = r#"{"error":{"code":400,"message":"API key not valid.","details":[{"reason":"API_KEY_INVALID"}]}}"#;
        assert_eq!(google_key_problem(400, invalid), Some(GOOGLE_KEY_REFUSED));
        assert_eq!(google_key_problem(401, ""), Some(GOOGLE_KEY_REFUSED));
        assert_eq!(google_key_problem(403, "API_KEY_SERVICE_BLOCKED"), Some(GOOGLE_KEY_NOT_ALLOWED));
        assert_eq!(google_key_problem(400, "Invalid value at thinking_config"), None);
        let model = "Publisher Model `projects/1/models/gemini-demo` was not found or your project does not have access to it.";
        assert_eq!(google_key_problem(404, model), Some(GOOGLE_MODEL_NOT_GIVEN));
        assert_eq!([404, 429].map(|code| google_key_problem(code, "")), [None; 2]);
    }

    #[test]
    fn refused_key_message_explains_page_steps_not_terminal_command() {
        assert!(!GOOGLE_KEY_REFUSED.contains("eva lanes remove"), "{GOOGLE_KEY_REFUSED}");
        assert!(
            GOOGLE_KEY_REFUSED.contains("Models") && GOOGLE_KEY_REFUSED.contains("Manage"),
            "{GOOGLE_KEY_REFUSED}"
        );
    }

    #[test]
    fn credentials_file_path_is_never_in_debug_or_json() {
        let key_kind = crate::LaneKind::Vertex {
            project_id: String::new(),
            location: "global".into(),
            model: "gemini-demo".into(),
            fast_model: String::new(),
            api_key: Some(ApiKey::from_file("/home/user/private-dir/demo-key.txt")),
            credentials_file: None,
        };
        let sa_kind = crate::LaneKind::Vertex {
            project_id: "demo-project".into(),
            location: "global".into(),
            model: "gemini-demo".into(),
            fast_model: String::new(),
            api_key: None,
            credentials_file: Some(PathBuf::from("/home/user/private-dir/demo-sa.json")),
        };
        for kind in [&key_kind, &sa_kind] {
            for text in [format!("{kind:?}"), format!("{kind:#?}"), serde_json::to_string(kind).unwrap()] {
                for forbidden in ["private-dir", "demo-key.txt", "demo-sa.json"] {
                    assert!(!text.contains(forbidden), "leaked {forbidden}: {text}");
                }
            }
        }
    }
}

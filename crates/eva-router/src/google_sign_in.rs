//! Whether this computer has Google credentials. Only their existence is looked at: the Google Cloud
//! CLI reads them.
use std::env;
use std::path::{Path, PathBuf};

/// Reports a credential file hint. Only gcloud can verify the current user.
pub fn cached_google_credentials(home: Option<&Path>) -> bool {
    // gcloud uses the file of this variable first, whatever its own folder is.
    if env::var_os("GOOGLE_APPLICATION_CREDENTIALS").is_some_and(|file| Path::new(&file).is_file()) {
        return true;
    }
    if let Some(dir) = env::var_os("CLOUDSDK_CONFIG").filter(|p| !p.is_empty()) {
        return PathBuf::from(dir).join("application_default_credentials.json").is_file();
    }
    gcloud_adc_exists(home)
}

/// gcloud keeps a log of each call, and that log can hold the token that it printed. Eva asks for
/// tokens often, so her calls leave no log.
pub const GCLOUD_KEEPS_NO_LOG: (&str, &str) = ("CLOUDSDK_CORE_DISABLE_FILE_LOGGING", "1");

/// Existence-only check for a personal `gcloud` Application Default Credentials file, ignoring
/// `GOOGLE_APPLICATION_CREDENTIALS`. Never opens or reads any file.
pub fn personal_gcloud_adc_exists(home: Option<&Path>) -> bool {
    if let Some(dir) = env::var_os("CLOUDSDK_CONFIG").filter(|p| !p.is_empty()) {
        if PathBuf::from(dir)
            .join("application_default_credentials.json")
            .is_file()
        {
            return true;
        }
    }
    if let Some(home) = home {
        let unix_adc = home
            .join(".config")
            .join("gcloud")
            .join("application_default_credentials.json");
        if unix_adc.is_file() {
            return true;
        }
        if let Ok(appdata) = env::var("APPDATA") {
            let win_adc = PathBuf::from(appdata)
                .join("gcloud")
                .join("application_default_credentials.json");
            if win_adc.is_file() {
                return true;
            }
        }
    }
    false
}

/// Existence-only check for Google Application Default Credentials (never opens or reads the file).
pub fn gcloud_adc_exists(home: Option<&Path>) -> bool {
    if let Ok(explicit) = env::var("GOOGLE_APPLICATION_CREDENTIALS") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() && Path::new(trimmed).is_file() {
            return true;
        }
    }
    personal_gcloud_adc_exists(home)
}

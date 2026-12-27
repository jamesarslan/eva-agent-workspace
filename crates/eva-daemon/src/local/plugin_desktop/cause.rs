//! Why a desktop request ended without a result: a sentence and the next step for each cause.
use super::{BROKEN, DENIED, LOCKED};
use serde::Deserialize;

const SILENT: &str = "DSH Computer Use, the helper program that Eva installed, did not answer. Try again. If that does not help, repair it in Plugins.";
const SEVERAL: &str = "More than one open app has this name. Close the ones you do not mean, then try again.";
const CLOSED: &str = "The app ended before it answered. Open it yourself, then try again.";
const CHANGED: &str = "The app changed while Eva asked for it. Try again.";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(in crate::local) enum Permission {
    Accessibility,
    ScreenRecording,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Cause {
    /// One of Eva's own sentences.
    Eva(&'static str),
    NoApp(String),
    Missing(Permission),
    /// Words of the pinned package for something Eva has no sentence for.
    Program(String),
}

impl From<&'static str> for Cause {
    fn from(text: &'static str) -> Self {
        Self::Eva(text)
    }
}

impl Cause {
    pub fn text(&self) -> String {
        match self {
            Self::Eva(text) => (*text).into(),
            Self::NoApp(name) => format!("There is no app called {name} on this Mac. Choose one from the list."),
            Self::Missing(permission) => {
                let (may, page) = match permission {
                    Permission::Accessibility => ("control other apps", "Accessibility"),
                    Permission::ScreenRecording => ("see the screen", "Screen Recording"),
                };
                format!("macOS does not let DSH Computer Use {may} yet. That is the helper program that Eva installed. Switch it on under {page}, then try again.")
            }
            Self::Program(said) => format!("Computer Use stopped. It said: {said}"),
        }
    }

    /// The model gets no words of the package: they could hold a name or a path.
    pub fn for_model(&self) -> String {
        match self {
            Self::Program(_) => "Computer Use stopped.".into(),
            known => known.text(),
        }
    }

    /// Tells the page which button helps.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoApp(_) => "desktop_no_app",
            Self::Missing(Permission::Accessibility) => "desktop_accessibility",
            Self::Missing(Permission::ScreenRecording) => "desktop_screen_recording",
            Self::Eva(SILENT | BROKEN) => "desktop_repair",
            _ => "desktop_request",
        }
    }

    /// Read a failure of the pinned package. It names each cause with a code in capitals.
    pub fn of_program(text: &str, app: &str) -> Self {
        let has = |words: &str| text.contains(words);
        let known = if has("APP_UNAVAILABLE") {
            return if has("No running or installed application") { Self::NoApp(app.into()) } else { Self::Eva(CLOSED) };
        } else if has("PERMISSION_DENIED") && has("Accessibility") {
            return Self::Missing(Permission::Accessibility);
        } else if has("PERMISSION_DENIED") && has("Screen Recording") {
            return Self::Missing(Permission::ScreenRecording);
        } else if has("SESSION_LOCKED") || has("SESSION_UNAVAILABLE") {
            Some(LOCKED)
        } else if has("APP_ACCESS_DENIED") || has("APP_ACCESS_REVOKED") {
            Some(DENIED)
        } else if has("AMBIGUOUS_APP") {
            Some(SEVERAL)
        } else if has("STALE_APP") {
            Some(CHANGED)
        } else if ["TIMEOUT", "STARTUP", "EOF", "IO", "EXITED", "CLOSED", "UNRESPONSIVE", "CLEANUP", "PROTOCOL"]
            .iter().any(|end| has(&format!("NATIVE_{end}"))) || has("NATIVE_CONNECT_TIMEOUT")
        {
            Some(SILENT)
        } else if has("not available on this Host") || has("unknown tool") {
            Some(BROKEN)
        } else {
            None
        };
        known.map_or_else(|| Self::Program(own_words(text)), Self::Eva)
    }
}

/// The first line without its code, keys and private folders.
fn own_words(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let is_code = |part: &str| part.ends_with("Error") || (part.contains('_') && part.chars().all(|c| c.is_ascii_uppercase() || c == '_'));
    let mut words = line;
    while let Some((_, rest)) = words.split_once(": ").filter(|(part, _)| is_code(part)) {
        words = rest;
    }
    let words = crate::secrets::without_keys(&eva_mcp::one_line(words));
    if words.is_empty() { "nothing more.".into() } else { words }
}

use crate::paths::{is_valid_session_id, strip_verbatim_prefix};
use crate::types::{SessionError, SessionSummary};

pub const UNAVAILABLE: &str =
    "This session is no longer available in this project; pick another one.";

/// Why Eva does not go on with a session that its program still has open: two programs would
/// write to the same history.
pub fn still_open(harness: &str) -> String {
    format!("This session is still open in {harness}. Go on there, or start a new chat with its history.")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResumeField {
    Path,
    Session,
}

pub(crate) struct ResumeSpec {
    pub cli: &'static str,
    pub field: ResumeField,
    pub before: &'static [&'static str],
    pub bare: &'static [&'static str],
}

pub(crate) fn resume_spec(harness: &str) -> Option<ResumeSpec> {
    match harness {
        "OMP" => Some(ResumeSpec {
            cli: "omp",
            field: ResumeField::Path,
            before: &["--resume"],
            bare: &["--resume"],
        }),
        "Pi" => Some(ResumeSpec {
            cli: "pi",
            field: ResumeField::Path,
            before: &["--session"],
            bare: &["--resume"],
        }),
        "Claude Code" => Some(ResumeSpec {
            cli: "claude",
            field: ResumeField::Session,
            before: &["--resume"],
            bare: &["--resume"],
        }),
        "Codex" => Some(ResumeSpec {
            cli: "codex",
            field: ResumeField::Session,
            before: &["resume"],
            bare: &["resume"],
        }),
        "opencode" => Some(ResumeSpec {
            cli: "opencode",
            field: ResumeField::Session,
            before: &["--session"],
            bare: &["--continue"],
        }),
        "Hermes" => Some(ResumeSpec {
            cli: "hermes",
            field: ResumeField::Session,
            before: &["--resume"],
            bare: &["--continue"],
        }),
        _ => None,
    }
}

/// Returns the CLI arguments that resume a session (or bare resume arguments when `row` is `None`).
pub fn resume_args(
    harness: &str,
    row: Option<&SessionSummary>,
) -> Result<Vec<String>, SessionError> {
    let Some(spec) = resume_spec(harness) else {
        return Err(SessionError::UnsupportedHarness(format!(
            "{harness} sessions cannot be resumed from Workbench; start a new session instead."
        )));
    };
    let Some(row) = row else {
        return Ok(spec.bare.iter().map(|s| (*s).to_string()).collect());
    };
    match spec.field {
        ResumeField::Session => {
            if !is_valid_session_id(&row.session) {
                return Err(SessionError::Unavailable(UNAVAILABLE.to_string()));
            }
            let mut out: Vec<String> = spec.before.iter().map(|s| (*s).to_string()).collect();
            out.push(row.session.clone());
            if let Some(profile) = hermes_profile(row) {
                out.splice(0..0, ["-p".to_string(), profile]);
            }
            Ok(out)
        }
        ResumeField::Path => {
            let clean_path = strip_verbatim_prefix(&row.path);
            if clean_path.is_empty() || clean_path.starts_with('-') {
                return Err(SessionError::Unavailable(UNAVAILABLE.to_string()));
            }
            let mut out: Vec<String> = spec.before.iter().map(|s| (*s).to_string()).collect();
            out.push(clean_path);
            Ok(out)
        }
    }
}

/// Hermes finds a session only in the profile it was started with.
fn hermes_profile(row: &SessionSummary) -> Option<String> {
    let home = std::path::Path::new(&row.home);
    let own = row.harness == "Hermes" && home.parent()?.file_name()? == "profiles";
    home.file_name()?.to_str().filter(|name| own && is_valid_session_id(name)).map(String::from)
}

fn is_windows_plain(arg: &str) -> bool {
    !arg.is_empty()
        && arg.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/' | b'\\' | b'-')
        })
}

fn is_windows_odd(arg: &str) -> bool {
    if arg.ends_with('\\') {
        return true;
    }
    arg.chars().any(|c| {
        matches!(
            c,
            '"' | '%'
                | '$'
                | '`'
                | '!'
                | '^'
                | '\u{201c}'
                | '\u{201d}'
                | '\u{201e}'
                | '\u{201f}'
                | '\x00'..='\x1f'
                | '\x7f'
        )
    })
}

/// Formats one command line that both `cmd.exe` and PowerShell parse identically,
/// or returns `""` when an argument cannot be safely represented for both.
pub fn windows_line<S: AsRef<str>>(args: &[S]) -> String {
    if args.iter().any(|a| is_windows_odd(a.as_ref())) {
        return String::new();
    }
    args.iter()
        .map(|a| {
            let s = a.as_ref();
            if is_windows_plain(s) {
                s.to_string()
            } else {
                format!("\"{s}\"")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_posix_safe(arg: &str) -> bool {
    !arg.is_empty()
        && arg.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'_' | b'@' | b'%' | b'+' | b'=' | b':' | b',' | b'.' | b'/' | b'-')
        })
}

/// Formats one POSIX shell command line (matching Python `shlex.join`).
pub fn posix_line<S: AsRef<str>>(args: &[S]) -> String {
    args.iter()
        .map(|a| {
            let s = a.as_ref();
            if is_posix_safe(s) {
                s.to_string()
            } else if s.is_empty() {
                "''".to_string()
            } else {
                format!("'{}'", s.replace('\'', "'\"'\"'"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Formats the user-typeable resume command for `row` on the given platform.
pub fn typed(harness: &str, row: &SessionSummary, windows: bool) -> Result<String, SessionError> {
    let Some(spec) = resume_spec(harness) else {
        return Err(SessionError::UnsupportedHarness(format!(
            "{harness} sessions cannot be resumed from Workbench; start a new session instead."
        )));
    };
    let mut args = vec![spec.cli.to_string()];
    args.extend(resume_args(harness, Some(row))?);
    if windows {
        Ok(windows_line(&args))
    } else {
        Ok(posix_line(&args))
    }
}

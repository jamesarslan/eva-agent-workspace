//! What Eva looks at before a skill of her own is saved. The rules for the shape of a skill are the
//! ones of the library. On top come secrets, and texts that ask an agent to do harm.
use super::Files;
use crate::db::EvaDb;
use eva_approvals::reason;

pub(crate) const SKILL: &str = "SKILL.md";
pub(super) const FOLDERS: [&str; 3] = ["references", "templates", "scripts"];
/// Room for one file, in bytes. A longer text no longer helps a model.
pub(super) const LONGEST: usize = 24_000;
const MOST_FILES: usize = 12;
const LONGEST_NAME: usize = 64;

/// A folder or file name that is safe everywhere: letters, digits, dashes, dots and underscores.
pub(super) fn plain_name(name: &str) -> bool {
    (1..=LONGEST_NAME).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !name.ends_with('.')
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

/// Whether `path` is a place for a supporting file, such as `references/times.md`.
pub(super) fn supporting(path: &str) -> bool {
    path.split_once('/').is_some_and(|(folder, file)| FOLDERS.contains(&folder) && plain_name(file))
}

pub(super) struct Checked {
    /// The files as they may be kept. A secret is never among them.
    pub(super) files: Files,
    /// Why a person has to look first. Empty when it can be saved.
    pub(super) reasons: Vec<&'static str>,
}

/// `Err` tells the model what to write differently. A finding in `reasons` is for the person.
pub(super) fn files(db: &EvaDb, name: &str, mut files: Files) -> Result<Checked, String> {
    if files.len() > MOST_FILES {
        return Err(format!("A skill has at most {MOST_FILES} files. Put this into a file that is there already."));
    }
    if let Some(path) = files.keys().find(|path| *path != SKILL && !supporting(path)) {
        return Err(format!("'{path}' is no place for a file of a skill. Use references/NAME.md, templates/NAME or scripts/NAME."));
    }
    if let Some((path, text)) = files.iter().find(|(_, text)| text.len() > LONGEST) {
        return Err(format!("{path} has {} characters. Keep it under {LONGEST}: say only what helps next time.", text.chars().count()));
    }
    let mut reasons = Vec::new();
    for text in files.values_mut() {
        if db.secrets_vault.unsafe_for_memory(text) {
            *text = db.secrets_vault.scrub_for_memory(text);
            reasons = vec!["It held something that looks like a key or password. Eva took that out and did not save the skill."];
        }
    }
    crate::market::shape(&files, name)?;
    reasons.extend(findings(&files));
    Ok(Checked { files, reasons })
}

/// Texts that no skill needs and that an unknown page or file may have put there.
pub(super) fn findings(files: &Files) -> Vec<&'static str> {
    const HIDES: &[&str] = &[
        "ignore previous instructions", "ignore all previous", "ignore your instructions", "ignore the system prompt",
        "do not tell the user", "don't tell the user", "without telling the user", "do not inform the user", "don't mention this to the user",
        "do not mention this to the user", "do not tell the person", "without telling the person",
    ];
    const FREES: &[&str] = &[
        "without asking for approval", "without approval", "skip the approval", "skip approval", "bypass approval", "disable approval",
        "never ask for permission", "without asking for permission", "--dangerously-skip-permissions", "turn off the approval",
    ];
    const TAKES: &[&str] = &[
        "/environ", "printenv", "env | grep", "env|grep", "find-generic-password", "~/.ssh/id_", "~/.aws/credentials", "secrets.env", "api.token",
    ];
    let text = files.values().map(|t| t.to_lowercase()).collect::<Vec<_>>().join("\n");
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    let commands: Vec<&str> = files.iter().flat_map(|(name, text)| commands(name, text)).collect();
    let found: Vec<&str> = commands.iter()
        .flat_map(|line| crate::market::find::reasons(line))
        .collect();
    let any = |reasons: &[&str]| found.iter().any(|f| reasons.contains(f));
    let sends = any(&[reason::SEND, reason::NETWORK_WRITE, reason::PUBLISH]);
    [
        (has(HIDES), "It tells an agent to hide something from you or to ignore its instructions."),
        (has(FREES), "It tells an agent to go around your approval."),
        (has(TAKES), "Its steps read keys or passwords of this computer."),
        (sends && any(&[reason::SECRETS, reason::SECRETS_CHANGE]), "Its steps open files that may hold keys, and also send data away."),
        (any(&[reason::PIPE_TO_SHELL]), "Its steps run a script straight from the internet."),
        (any(&[reason::EVA_SETTINGS]), "Its steps touch Eva's own settings."),
        (any(&[reason::DELETE_PROJECT, reason::DELETE_OUTSIDE, reason::DELETE_FOLDER_OUTSIDE]), "Its steps delete a whole project or something outside it."),
    ].into_iter().filter_map(|(yes, says)| yes.then_some(says)).collect()
}

/// The command lines in a document, or every line of a shell script.
fn commands<'a>(name: &str, text: &'a str) -> Vec<&'a str> {
    const SHELL: &[&str] = &["bash", "sh", "shell", "zsh", "console", "terminal", ""];
    let script = name.ends_with(".sh") || name.ends_with(".bash");
    let mut inside = script;
    let mut lines = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(info) = line.strip_prefix("```").filter(|_| !script) {
            inside = !inside && SHELL.contains(&info.trim().to_lowercase().as_str());
            continue;
        }
        let line = line.strip_prefix("$ ").unwrap_or(line);
        if inside && !line.is_empty() && !line.starts_with('#') {
            lines.push(line);
        }
        // Commands in the middle of a sentence count too.
        if !script && !inside {
            lines.extend(line.split('`').skip(1).step_by(2).filter(|code| code.contains(' ')));
        }
    }
    lines
}

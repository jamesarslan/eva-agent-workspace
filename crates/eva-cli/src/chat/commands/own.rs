//! Commands that are only a message: Eva's own /review and /init, and the files of the person and
//! of the project. Nothing in such a file is run.

use super::person;
use super::shared::Then;
use crate::eva_data_dir;
use eva_tui::{Answer, Command, Keys, Message, Paint, Screen};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const REVIEW: &str = include_str!("review.md");
const INIT: &str = include_str!("init.md");
const PLAN: &str = include_str!("plan.md");
const LARGEST: u64 = 32 * 1024;
/// Checksums of the project's commands that the person agreed to.
const AGREED: &str = "terminal/project-commands.json";

/// The message behind /review, /init and /plan.
pub(crate) fn built_in(name: &str, rest: &str) -> Option<Then> {
    let text = match name {
        "review" => REVIEW,
        "init" => INIT,
        "plan" => PLAN,
        _ => return None,
    };
    let more = if name == "plan" { format!("\n{}", rest.trim()) } else if rest.trim().is_empty() { String::new() } else { format!("\nThe person adds: {}", rest.trim()) };
    Some(Then::Say(only_text(format!("{}{more}", text.trim_end()))))
}

fn only_text(text: String) -> Message {
    let mut message = Message::from(text);
    message.plain = true;
    message
}

/// A command in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Own {
    pub(crate) name: String,
    about: String,
    text: String,
    /// The file belongs to the project, so somebody else may have written it.
    project: Option<PathBuf>,
}

impl Own {
    pub(crate) fn command(&self) -> Command {
        let mark = if self.project.is_some() { "(this project)" } else { "(yours)" };
        Command { mark, takes: true, name: self.name.clone().into(), help: if self.about.is_empty() { "A text to send".into() } else { self.about.clone().into() }, ..Command::new("", "") }
    }

    /// The text with the words of the person in it. `None` when it would be a command itself, or too long.
    fn filled(&self, rest: &str) -> Option<String> {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let mut out = String::new();
        let mut left = self.text.as_str();
        let mut placed = false;
        while let Some(at) = left.find('$') {
            out.push_str(&left[..at]);
            left = &left[at + 1..];
            if let Some(after) = left.strip_prefix("ARGUMENTS") {
                out.push_str(rest.trim());
                (left, placed) = (after, true);
            } else if let Some(n) = left.chars().next().and_then(|c| c.to_digit(10)).filter(|n| *n > 0) {
                out.push_str(words.get(n as usize - 1).copied().unwrap_or(""));
                (left, placed) = (&left[1..], true);
            } else {
                out.push('$');
            }
        }
        out.push_str(left);
        if !placed && !words.is_empty() {
            out = format!("{}\n\n{}", out.trim_end(), rest.trim());
        }
        let out = out.trim().to_string();
        (!out.is_empty() && !out.starts_with(['/', '!']) && out.len() as u64 <= LARGEST).then_some(out)
    }
}

/// The commands in files, without those that have the name of one of Eva's.
pub(crate) fn all(folder: Option<&Path>, taken: &[Command]) -> Vec<Own> {
    let home = eva_data_dir().join("commands");
    let mut places = vec![(home, None)];
    if let Some(folder) = folder {
        places.extend([".eva", ".claude"].map(|name| (folder.join(name).join("commands"), Some(folder))));
    }
    let mut found: Vec<Own> = Vec::new();
    for (place, project) in places {
        let mut files: Vec<PathBuf> = std::fs::read_dir(place).into_iter().flatten().flatten().map(|file| file.path()).collect();
        files.sort();
        for file in files {
            let Some(own) = read(&file, project) else { continue };
            let is = |command: &Command| command.name == own.name || command.also.contains(&own.name.as_str());
            if !taken.iter().any(is) && !found.iter().any(|other| other.name == own.name) {
                found.push(own);
            }
        }
    }
    found
}

fn read(file: &Path, project: Option<&Path>) -> Option<Own> {
    let name = file.file_name()?.to_str()?.strip_suffix(".md")?.to_string();
    let fits = !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    // A link could show a file from outside the project.
    let is_file = file.symlink_metadata().is_ok_and(|file| file.is_file() && file.len() <= LARGEST);
    if !fits || !is_file {
        return None;
    }
    let text = std::fs::read_to_string(file).ok()?.replace("\r\n", "\n");
    let (mut about, mut body) = (String::new(), text.as_str());
    if let Some((head, rest)) = text.strip_prefix("---\n").and_then(|text| text.split_once("\n---")) {
        body = rest.split_once('\n').map_or("", |(_, rest)| rest);
        let line = head.lines().find_map(|line| line.strip_prefix("description:"));
        about = eva_tui::clean(line.unwrap_or_default().trim().trim_matches(['"', '\''])).chars().take(60).collect();
    }
    let body = eva_tui::clean(body.trim());
    (!body.is_empty()).then(|| Own { name: name.to_lowercase(), about, text: body, project: project.map(PathBuf::from) })
}

/// Turn the command into a message. What comes from the project is shown and asked about the first
/// time, and again after it changed.
pub(crate) fn run<K: Keys, W: Write>(screen: &mut Screen<K, W>, own: &Own, rest: &str) -> io::Result<Then> {
    let Some(text) = own.filled(rest) else {
        screen.say(&format!("/{} cannot be sent: it is empty, too long, or starts with / or !.", own.name), Paint::warn)?;
        return Ok(Then::Stay);
    };
    if let Some(project) = &own.project {
        let file = eva_data_dir().join(AGREED);
        let mut agreed: BTreeMap<String, String> = std::fs::read(&file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let key = format!("{}\n{}", project.display(), own.name);
        let now = checksum(&own.text);
        if agreed.get(&key) != Some(&now) {
            if !person::only(screen, person::changes_eva)? {
                return Ok(Then::Stay);
            }
            screen.say(&format!("/{} is a file of this project. It would send:", own.name), Paint::bold)?;
            screen.say(&eva_tui::clean(&text), |_, row| row.to_string())?;
            if screen.choose("Send this to Eva?", &[('y', "Yes"), ('n', "No")], || None)? != Answer::Key('y') {
                return Ok(Then::Stay);
            }
            agreed.insert(key, now);
            let _ = file.parent().map(std::fs::create_dir_all);
            if let Ok(text) = serde_json::to_vec(&agreed) {
                // It only asks again when this cannot be kept.
                let _ = std::fs::write(&file, text);
            }
        }
    }
    Ok(Then::Say(only_text(text)))
}

fn checksum(text: &str) -> String {
    eva_harness::checksum(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(text: &str) -> Own {
        Own { name: "x".into(), about: String::new(), text: text.into(), project: None }
    }

    #[test]
    fn the_words_go_where_the_file_wants_them() {
        assert_eq!(own("Fix $1 in $2 for $5").filled("a b").unwrap(), "Fix a in b for");
        assert_eq!(own("Fix: $ARGUMENTS").filled(" a b ").unwrap(), "Fix: a b");
        assert_eq!(own("Costs $ and $x").filled("a").unwrap(), "Costs $ and $x\n\na");
        assert_eq!(own("$1").filled("$ARGUMENTS").unwrap(), "$ARGUMENTS", "what was typed is not read again");
        for refused in ["$1", "$ARGUMENTS"] {
            assert_eq!(own(refused).filled("/quit"), None, "it is never a command");
            assert_eq!(own(refused).filled("!ls"), None);
        }
    }

    #[test]
    fn a_file_never_takes_the_name_of_a_command_of_eva() {
        let folder = tempfile::tempdir().unwrap();
        let place = folder.path().join(".claude/commands");
        std::fs::create_dir_all(&place).unwrap();
        for (name, text) in [
            ("undo.md", "Not this"), ("restore.md", "Nor this"), ("Tidy.md", "---\ndescription: \"Tidy up\"\nallowed-tools: Bash\n---\nTidy !`rm x` $1"),
            ("two words.md", "x"), ("empty.md", "---\ndescription: x\n---\n"), ("notes.txt", "x"),
        ] {
            std::fs::write(place.join(name), text).unwrap();
        }
        let found = all(Some(folder.path()), &super::super::commands_for(super::super::Surface::Chat));
        let found: Vec<&Own> = found.iter().filter(|own| own.project.is_some()).collect();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].name.as_str(), found[0].text.as_str()), ("tidy", "Tidy !`rm x` $1"), "what looks like a command is only text");
        let shown = found[0].command();
        assert_eq!((&*shown.help, shown.mark), ("Tidy up", "(this project)"));
    }
}

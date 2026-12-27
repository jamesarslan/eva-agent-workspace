//! Full access: Eva does everything in this conversation without a question. A person says yes to
//! it once on a computer, and can make it the start for a folder or for all of them. Both are kept
//! in Eva's own settings file, never in a project.
//!
//! A program can write into that file, because it runs as the same person. So Eva notes beside it
//! what a person chose through her, and only what stands in both counts. That is no wall: a program
//! made to deceive Eva can write the note too.

use crate::asking_off::{a_person_for_sure, started_by_eva};
use crate::settings_cmd::settings_path;
use eva_tui::{Answer, Keys, Paint, Screen};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use serde_json::json;
use toml_edit::{value, Array, DocumentMut};

/// The part of the settings file. `eva settings set` knows the same names.
const SECTION: &str = "full_access";
pub(crate) const NAMES: [&str; 3] = ["full_access.understood", "full_access.always", "full_access.folders"];

pub(crate) const WARNING: &str = "Full access: Eva then runs every command, changes and deletes files anywhere on this computer and uses the network, without asking. A page or a file that she reads can mislead her. Use it only where you can live with the damage.\nShe still refuses to wipe a disk or a home folder, and to change her own safety settings. /ask ends it.";
const TITLE: &str = "Start with full access?";
const YES: [(char, &str); 2] = [('y', "Yes, I understand. Do not show this again"), ('n', "No, ask me as usual")];
pub(crate) const ON: &str = "Full access. Eva asks nothing now. /ask ends it.";
pub(crate) const ON_RUN: &str = "Full access. Eva asks nothing for this run.";
const BY_EVA: &str = "Only a person can give full access, in a terminal of their own. This one was started by Eva.";
const NOT_YET: &str = "Nobody said yes to full access on this computer yet. A person says it once in a terminal: eva --yolo. For computers where nobody sits, docs/safety.md of Eva tells how.";
/// Says yes for one run. Nothing of it stays, so no program can use it to give more to the next one.
const FOR_ONE_RUN: &str = "EVA_FULL_ACCESS";
const NO_TERMINAL: &str = "Full access is switched on in a terminal, by a person. Type this there, or eva --yolo.";
/// Said once at the start, when the settings file wants more than a person chose.
pub(crate) const NOT_CHOSEN: &str = "settings.toml wants full access, but nobody chose that in Eva, so it does not count. If you want it, type /mode full here or /mode full always.";

/// What `[full_access]` in `settings.toml` explicitly writes (each `None` when absent).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Written {
    pub(crate) understood: Option<bool>,
    pub(crate) always: Option<bool>,
    pub(crate) folders: Option<Vec<PathBuf>>,
}

impl Written {
    pub(crate) fn read(settings: Option<&toml::Table>) -> Self {
        let Some(part) = settings.and_then(|file| file.get(SECTION)?.as_table()) else { return Self::default() };
        let folders = part.get("folders").and_then(toml::Value::as_array).map(|list| {
            list.iter().filter_map(|folder| folder.as_str().map(PathBuf::from)).collect()
        });
        Self {
            understood: part.get("understood").and_then(toml::Value::as_bool),
            always: part.get("always").and_then(toml::Value::as_bool),
            folders,
        }
    }

    pub(crate) fn here() -> Self {
        let file = std::fs::read_to_string(settings_path()).ok().and_then(|text| text.parse().ok());
        Self::read(file.as_ref())
    }

    /// Whether the file says more than what counts, which is what a person chose.
    pub(crate) fn asks_for_more_than(&self, counts: &Standing) -> bool {
        (self.understood == Some(true) && !counts.understood)
            || (self.always == Some(true) && !counts.always)
            || self.folders.as_ref().is_some_and(|all| all.len() > counts.folders.len())
    }
}

/// What the person decided for this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Standing {
    /// The warning was read and answered with yes.
    pub(crate) understood: bool,
    pub(crate) always: bool,
    pub(crate) folders: Vec<PathBuf>,
}

/// Where conversations begin with full access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    Folder,
    All,
}

impl Standing {
    pub(crate) fn read(settings: Option<&toml::Table>) -> Self {
        let written = Written::read(settings);
        Self {
            understood: written.understood.unwrap_or(false),
            always: written.always.unwrap_or(false),
            folders: written.folders.unwrap_or_default(),
        }
    }

    pub(crate) fn at(settings: &Path) -> Self {
        let file = std::fs::read_to_string(settings).ok().and_then(|text| text.parse().ok());
        Self::read(file.as_ref()).chosen(std::fs::read_to_string(note_of(settings)).ok().as_deref())
    }

    pub(crate) fn here() -> Self {
        Self::at(&settings_path())
    }

    /// Only what stands in the note as well.
    pub(crate) fn chosen(self, note: Option<&str>) -> Self {
        let note: serde_json::Value = note.and_then(|note| serde_json::from_str(note).ok()).unwrap_or_default();
        let noted = |folder: &PathBuf| note["folders"].as_array().is_some_and(|all| all.iter().any(|one| one.as_str().map(Path::new) == Some(folder)));
        Self {
            understood: self.understood && note["understood"] == true,
            always: self.always && note["always"] == true,
            folders: self.folders.into_iter().filter(noted).collect(),
        }
    }

    fn note(&self) -> String {
        json!({ "understood": self.understood, "always": self.always, "folders": self.folders }).to_string()
    }

    /// Whether a person chose that conversations in this folder begin with full access. Without the
    /// yes nobody did. Who started this program is asked when it is given.
    pub(crate) fn begins(&self, folder: &Path) -> bool {
        self.understood && (self.always || self.folders.iter().any(|known| known == folder))
    }
}

/// The note about what a person chose, beside the settings file.
pub(crate) fn note_of(settings: &Path) -> PathBuf {
    settings.with_file_name("full-access.json")
}

/// Change the settings file, for a person only. What stood there and nobody chose does not become
/// theirs with it.
fn keep(change: impl FnOnce(&mut toml_edit::Table)) -> Result<(), String> {
    let was = Standing::here();
    let mut now = Standing::default();
    keep_in(&settings_path(), SECTION, started_by_eva(), |part| {
        part["understood"] = value(was.understood);
        part["always"] = value(was.always);
        part["folders"] = value(was.folders.iter().map(|folder| folder.to_string_lossy().into_owned()).collect::<Array>());
        change(part);
        now = Standing::read(format!("[{SECTION}]\n{part}").parse().ok().as_ref());
    })?;
    crate::lanes_cmd::write_file_atomic(&note_of(&settings_path()), &now.note())
}

/// The same for another part that is only for a person.
pub(crate) fn keep_part(section: &str, change: impl FnOnce(&mut toml_edit::Table)) -> Result<(), String> {
    if started_by_eva() {
        return Err("Only a person can change that, in a terminal of their own. This one was started by Eva.".into());
    }
    keep_in(&settings_path(), section, false, change)
}

/// Taking something away is open to everybody: it gives nobody more.
pub(crate) fn unset_part(section: &str, key: &str) -> Result<bool, String> {
    let mut was = false;
    keep_in(&settings_path(), section, false, |part| was = part.remove(key).is_some())?;
    Ok(was)
}

fn keep_in(path: &Path, section: &str, by_eva: bool, change: impl FnOnce(&mut toml_edit::Table)) -> Result<(), String> {
    if by_eva {
        return Err(BY_EVA.into());
    }
    let _held = crate::lanes_cmd::hold_settings(path);
    let cannot = |what: &str, why: &dyn std::fmt::Display| format!("{} cannot be {what}: {why}", path.display());
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(cannot("read", &e)),
    };
    let mut file: DocumentMut = text.parse().map_err(|e| cannot("read", &e))?;
    let part = file.entry(section).or_insert_with(toml_edit::table).as_table_mut();
    change(part.ok_or_else(|| cannot("changed", &format!("{section} is no part of its own")))?);
    crate::lanes_cmd::write_file_atomic(path, &file.to_string())
}

/// Begin with full access from now on, or no longer. `None` ends it here and in general.
pub(crate) fn always(folder: &Path, start: Option<Start>) -> Result<String, String> {
    let mut folders = Standing::here().folders;
    folders.retain(|known| known != folder);
    if start == Some(Start::Folder) {
        folders.push(folder.to_path_buf());
    }
    keep(|part| {
        part["folders"] = value(folders.iter().map(|folder| folder.to_string_lossy().into_owned()).collect::<Array>());
        if start != Some(Start::Folder) {
            part["always"] = value(start == Some(Start::All));
        }
    })?;
    Ok(match start {
        Some(Start::Folder) => "From now on eva starts with full access in this folder.",
        Some(Start::All) => "From now on eva starts with full access in every folder.",
        None => "From now on eva starts as usual here.",
    }
    .into())
}

/// `eva settings set full_access...`. A script of a project has no terminal, or an agent above it.
pub(crate) fn set(name: &str, words: &str) -> Result<String, String> {
    let gives = !matches!(words.trim().to_ascii_lowercase().as_str(), "no" | "off" | "false" | "");
    if gives && !started_by_eva() && !io::stdin().is_terminal() && !a_person_for_sure() {
        return Err(NO_TERMINAL.into());
    }
    let key = NAMES.iter().find(|known| **known == name).and_then(|name| name.split_once('.')).ok_or("There is no such setting.")?.1;
    if key == "folders" {
        let folders: Vec<String> = words.split(',').map(str::trim).filter(|word| !word.is_empty()).map(str::to_string).collect();
        if let Some(short) = folders.iter().find(|folder| !Path::new(folder).is_absolute()) {
            return Err(format!("{name} wants full paths, with a comma between them, not '{short}'."));
        }
        let real = |folder: &String| Path::new(folder).canonicalize().map_or_else(|_| folder.clone(), |real| real.to_string_lossy().into_owned());
        let folders: Vec<String> = folders.iter().map(real).collect();
        let said = folders.join(", ");
        return keep(|part| part[key] = value(folders.into_iter().collect::<Array>())).map(|()| said);
    }
    let on = match words.trim().to_ascii_lowercase().as_str() {
        "yes" | "on" | "true" => true,
        "no" | "off" | "false" => false,
        other => return Err(format!("{name} is yes or no, not '{other}'.")),
    };
    keep(|part| part[key] = value(on)).map(|()| if on { "yes" } else { "no" }.into())
}

pub(crate) fn unset(name: &str) -> Result<bool, String> {
    let key = NAMES.iter().find(|known| **known == name).and_then(|name| name.split_once('.')).ok_or("There is no such setting.")?.1;
    let was = unset_part(SECTION, key)?;
    crate::lanes_cmd::write_file_atomic(&note_of(&settings_path()), &Standing::here().note())?;
    Ok(was)
}

/// Whether the settings file wants full access here and nobody chose it.
pub(crate) fn is_wanted_only(folder: &Path) -> bool {
    let file = std::fs::read_to_string(settings_path()).ok().and_then(|text| text.parse().ok());
    Standing::read(file.as_ref()).begins(folder) && !Standing::here().begins(folder)
}

/// Ask once on a computer. The caller applies the scope the person chose.
pub(crate) fn confirm<K: Keys, W: Write>(screen: &mut Screen<K, W>) -> io::Result<bool> {
    crate::chat::commands::person::known(screen)?;
    if started_by_eva() {
        screen.say(BY_EVA, Paint::warn)?;
        return Ok(false);
    }
    if !Standing::here().understood {
        let question = format!("{TITLE}\n\n{WARNING}");
        if screen.choose(&question, &YES, || None)? != Answer::Key('y') {
            screen.say("Eva asks as before.", Paint::dim)?;
            return Ok(false);
        }
        if let Err(why) = keep(|part| part["understood"] = value(true)) {
            screen.say(&why, Paint::warn)?;
        }
    }
    Ok(true)
}

/// The same for `eva run`, which has no screen of its own.
pub(crate) fn may_run() -> Result<(), String> {
    if started_by_eva() {
        return Err(BY_EVA.into());
    }
    if Standing::here().understood || std::env::var(FOR_ONE_RUN).is_ok_and(|word| word == "understood") {
        return Ok(());
    }
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err(NOT_YET.into());
    }
    let paint = crate::terminal::printed(true);
    let warning = WARNING.trim_end_matches(" /ask ends it.");
    let answer = eva_tui::RawMode::enter()
        .and_then(|_raw| eva_tui::ask(&mut eva_tui::TerminalKeys, &mut io::stderr(), &format!("{TITLE}\n\n{warning}"), &YES, paint));
    match answer {
        Ok(Answer::Key('y')) => keep(|part| part["understood"] = value(true)),
        _ => Err("Nothing was started.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_standing_choice_needs_the_yes_and_counts_for_its_folder_only() {
        let read = |text: &str| Standing::read(Some(&text.parse().unwrap()));
        let here = Path::new("/srv/demo-repo");
        assert!(!Standing::read(None).begins(here) && !read("[full_access]\nalways = true").begins(here), "nobody said yes");
        let one = read("[full_access]\nunderstood = true\nfolders = [\"/srv/demo-repo\"]");
        assert!(one.begins(here) && !one.begins(Path::new("/srv/demo-repo/sub")) && !one.begins(Path::new("/srv")));
        assert!(read("[full_access]\nunderstood = true\nalways = true").begins(Path::new("/anywhere")));
        assert_eq!(read("full_access = 1"), Standing::default());
    }

    #[test]
    fn what_eva_started_cannot_write_it_and_the_rest_of_the_file_stays() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.toml");
        std::fs::write(&file, "# mine\n[terminal]\ntheme = \"auto\"\n").unwrap();
        assert_eq!(keep_in(&file, SECTION, true, |part| part["understood"] = value(true)), Err(BY_EVA.into()));
        assert!(!std::fs::read_to_string(&file).unwrap().contains("full_access"));
        keep_in(&file, SECTION, false, |part| part["understood"] = value(true)).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("# mine\n[terminal]") && Standing::read(Some(&text.parse().unwrap())).understood);
        std::fs::write(&file, "broken = [").unwrap();
        assert!(keep_in(&file, SECTION, false, |_| ()).is_err(), "a file with a mistake is left alone");
    }
}

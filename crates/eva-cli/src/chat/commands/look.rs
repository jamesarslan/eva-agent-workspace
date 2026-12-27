//! How Eva looks: /theme and /settings look. Both write the settings file, as `eva settings` does.

use super::person;
use crate::settings_cmd::{set_setting_in_file, settings_path};
use crate::terminal::{self, Wishes};
use crate::eva_data_dir;
use eva_tui::{Choice, Depth, Item, Keys, Line, Motion, Paint, Signs, Picker, Role, Screen, THEMES};
use std::io::{self, Write};
use std::path::Path;

/// The names of the themes: Eva's, then the files of the person.
fn themes(home: &Path) -> Vec<(String, &'static str)> {
    let mut all = vec![("auto".to_string(), "follows the background of the terminal")];
    all.extend(THEMES.iter().map(|name| (name.to_string(), "")));
    let files = std::fs::read_dir(home.join("themes")).into_iter().flatten().flatten();
    let mut own: Vec<String> = files.filter_map(|file| Some(file.file_name().to_str()?.strip_suffix(".toml")?.to_string())).collect();
    own.sort();
    all.extend(own.into_iter().filter(|name| !THEMES.contains(&name.as_str())).map(|name| (name, "yours")));
    all
}

/// Rows in every colour, to see whether a theme can be read here.
fn sample() -> Vec<Line> {
    vec![
        Line::new().with(Role::Accent, "› ").text("Make the discount count twice"),
        Line::new().with(Role::Ok, "✓ ").text("Changed src/sum.rs ").with(Role::Ok, "+4 ").with(Role::Bad, "-1"),
        Line::new().with(Role::Warn, "! ").text("Tests take long ").with(Role::Dim, "· 12 s"),
    ]
}

pub(super) fn theme<K: Keys, W: Write>(screen: &mut Screen<K, W>, wanted: &str) -> io::Result<bool> {
    if !person::only(screen, person::changes_eva)? {
        return Ok(true);
    }
    let mut name = wanted.trim().to_string();
    if name.is_empty() {
        let all = themes(&eva_data_dir());
        let now = Wishes::here().get("theme").to_string();
        let at = all.iter().position(|(name, _)| *name == now).unwrap_or(0);
        let items = all.iter().map(|(name, about)| Item::new(name, *about)).collect();
        let Some(chosen) = screen.pick("Which colours?", Picker::new(items, at), false)?.made() else { return Ok(false) };
        name.clone_from(&all[chosen[0]].0);
    }
    if set(screen, "theme", &name)? {
        let columns = screen.columns();
        screen.rows(sample().into_iter().map(|row| row.clip(columns)).collect())?;
    }
    Ok(true)
}

/// Write one setting of the terminal and use it at once where that is possible.
fn set<K: Keys, W: Write>(screen: &mut Screen<K, W>, key: &str, value: &str) -> io::Result<bool> {
    if let Err(why) = set_setting_in_file(&settings_path(), &format!("terminal.{key}"), value) {
        screen.say(&why, Paint::bad)?;
        return Ok(false);
    }
    if matches!(key, "theme" | "signs") {
        let paint = terminal::meet(&Wishes::here());
        screen.set_paint(paint);
        screen.say(&format!("{} is {value} now.", said(key)), Paint::dim)?;
        return Ok(true);
    }
    if key == "chat_names" {
        screen.say(&format!("{} is {value} now.", said(key)), Paint::dim)?;
        return Ok(true);
    }
    screen.say(&format!("{} is {value} the next time Eva starts in a terminal.", said(key)), Paint::dim)?;
    Ok(true)
}

/// A setting in plain words.
fn said(key: &str) -> &'static str {
    match key {
        "theme" => "The theme",
        "motion" => "Motion",
        "screen_reader" => "The screen reader mode",
        "art" => "The large picture at the very first start",
        "signs" => "The kind of signs",
        "title" => "The title of the window",
        "notify" => "A notice when Eva needs you",
        "thinking" => "Showing what the model thinks",
        "diff_rows" => "The number of rows of a change",
        "charts" => "Draw a small chart under tables of numbers",
        "chat_names" => "Name chats by itself",
        _ => "This setting",
    }
}

/// What Eva knows about this terminal, for /doctor.
pub(super) fn this_terminal<K: Keys, W: Write>(screen: &Screen<K, W>, commands: &[eva_tui::Command]) -> Vec<(&'static str, String)> {
    this_terminal_with(screen, commands, |name| std::env::var(name).ok().filter(|value| !value.is_empty()))
}

fn this_terminal_with<K: Keys, W: Write>(
    screen: &Screen<K, W>,
    commands: &[eva_tui::Command],
    env: impl Fn(&str) -> Option<String>,
) -> Vec<(&'static str, String)> {
    let paint = screen.paint();
    let mut name = env("TERM_PROGRAM").or_else(|| env("TERM")).unwrap_or_else(|| "not known".into());
    if env("TMUX").is_some() && !name.contains("tmux") {
        name.push_str(" in tmux");
    }
    if env("SSH_CONNECTION").is_some() || env("SSH_TTY").is_some() {
        name.push_str(", over SSH");
    }
    let colours = match paint.depth() {
        Depth::True => "all",
        Depth::Palette => "256",
        Depth::Basic => "16, the ones of the terminal",
        Depth::None => "none, because NO_COLOR is set",
        Depth::Plain => "none",
    };
    let motion = match (screen.motion(), eva_tui::why_still()) {
        (Motion::Full, _) => "the dot moves while Eva works".to_string(),
        (_, "") => "everything stands still".into(),
        (_, why) => format!("everything stands still. {why}"),
    };
    let letters = if paint.signs() == Signs::Ascii { "plain letters only, no signs" } else { "signs and all languages" };
    let mut facts = vec![
        ("Program", name),
        ("Columns", screen.columns().to_string()),
        ("Colours", colours.into()),
        ("Letters", letters.into()),
        ("Motion", motion),
    ];
    if env("TMUX").is_some() && commands.iter().any(|command| command.name == "background") {
        facts.push(("Keys", "press Ctrl+B twice to leave the work, because tmux takes the first one".into()));
    }
    facts
}

pub(super) fn settings<K: Keys, W: Write>(screen: &mut Screen<K, W>) -> io::Result<bool> {
    if !person::only(screen, person::changes_eva)? {
        return Ok(true);
    }
    let wishes = Wishes::here();
    let all: Vec<(String, String)> = wishes.all().map(|(name, value, _)| (name.trim_start_matches("terminal.").to_string(), value.to_string())).collect();
    let items = all.iter().map(|(key, value)| Item::new(said(key), value.clone())).collect();
    let Some(chosen) = screen.pick("How should Eva look?", Picker::new(items, 0), false)?.made() else { return Ok(false) };
    let (key, now) = &all[chosen[0]];
    if key == "theme" {
        return theme(screen, "");
    }
    let value = match terminal::words(key) {
        Some(words) => {
            let at = words.iter().position(|word| word == now).unwrap_or(0);
            let items = words.iter().map(|word| Item::new(*word, "")).collect();
            let Some(chosen) = screen.pick(said(key), Picker::new(items, at), false)?.made() else { return Ok(false) };
            words[chosen[0]].to_string()
        }
        None => match screen.ask_line(&format!("{} is {now}. A number from 0 to 200:", said(key)), false)? {
            Choice::Made(value) if !value.is_empty() => value,
            _ => return Ok(false),
        },
    };
    set(screen, key, &value)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_has_words_and_own_themes_are_in_the_list() {
        assert!(terminal::NAMES.iter().all(|name| said(name.trim_start_matches("terminal.")) != "This setting"));
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("themes")).unwrap();
        for file in ["harbour.toml", "notes.txt"] {
            std::fs::write(home.path().join("themes").join(file), "").unwrap();
        }
        let names: Vec<String> = themes(home.path()).into_iter().map(|(name, _)| name).collect();
        assert_eq!((names[0].as_str(), names.last().unwrap().as_str(), names.len()), ("auto", "harbour", THEMES.len() + 2));
    }

    #[test]
    fn this_terminal_advises_ctrl_b_only_where_background_exists() {
        use crate::chat::commands::{commands_for, Surface};
        let (screen, _) = eva_tui::testing::Reader::sit((80, 24), vec![]);
        let in_tmux = |name: &str| match name {
            "TMUX" => Some("/tmp/tmux-demo,1,0".into()),
            "TERM" => Some("tmux-256color".into()),
            _ => None,
        };
        let has_keys = |surface| this_terminal_with(&screen, &commands_for(surface), in_tmux).iter().any(|(k, _)| *k == "Keys");
        #[cfg(feature = "full")]
        assert!(has_keys(Surface::Local));
        #[cfg(not(feature = "full"))]
        assert!(!has_keys(Surface::Local));
        assert!(!has_keys(Surface::Home));
        assert!(has_keys(Surface::Chat));
        assert!(has_keys(Surface::Work));
    }
}

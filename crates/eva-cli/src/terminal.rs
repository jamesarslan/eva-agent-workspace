//! How Eva looks on this terminal: the `[terminal]` part of the settings file, the person's own
//! themes, and what the terminal can do.

use crate::eva_data_dir;
use crate::settings_cmd::settings_path;
use crate::front::Looks;
use eva_tui::{
    answered, ask_terminal, dark_by_environment, decide, depth, set_motion, Colour, Depth, ImageProtocol, Keys, Motion, Paint, Screen, Signs, Tell, Theme, Wish,
    COLOUR_NAMES, THEMES,
};
use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

/// A setting of `[terminal]`: its name, what it takes, and what holds without it.
struct Setting {
    name: &'static str,
    takes: Takes,
    without: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Takes {
    Theme,
    /// One of these words.
    Word(&'static [&'static str]),
    OnOff,
    Rows,
}

const SETTINGS: [Setting; 11] = [
    Setting { name: "theme", takes: Takes::Theme, without: "auto" },
    Setting { name: "motion", takes: Takes::Word(&["auto", "on", "off"]), without: "auto" },
    Setting { name: "screen_reader", takes: Takes::OnOff, without: "off" },
    Setting { name: "art", takes: Takes::OnOff, without: "on" },
    Setting { name: "signs", takes: Takes::Word(&["auto", "ascii"]), without: "auto" },
    Setting { name: "title", takes: Takes::OnOff, without: "on" },
    Setting { name: "notify", takes: Takes::OnOff, without: "on" },
    Setting { name: "thinking", takes: Takes::OnOff, without: "off" },
    Setting { name: "diff_rows", takes: Takes::Rows, without: "12" },
    Setting { name: "charts", takes: Takes::OnOff, without: "on" },
    Setting { name: "chat_names", takes: Takes::OnOff, without: "on" },
];

/// The names as `eva settings` writes them.
pub(crate) const NAMES: [&str; 11] = [
    "terminal.theme",
    "terminal.motion",
    "terminal.screen_reader",
    "terminal.art",
    "terminal.signs",
    "terminal.title",
    "terminal.notify",
    "terminal.thinking",
    "terminal.diff_rows",
    "terminal.charts",
    "terminal.chat_names",
];

const MOST_ROWS: u32 = 200;
/// The longest name of a theme file.
const NAME: usize = 40;

/// The name behind "terminal.", when it is one of ours.
pub(crate) fn key(name: &str) -> Option<&'static str> {
    let key = name.trim().strip_prefix("terminal.")?;
    SETTINGS.iter().find(|s| s.name == key).map(|s| s.name)
}

/// Whether `value` can be the setting `key`, and how it is written into the file.
pub(crate) fn checked(key: &str, value: &str, home: &Path) -> Result<String, String> {
    let setting = SETTINGS.iter().find(|s| s.name == key).ok_or_else(|| format!("There is no setting terminal.{key}."))?;
    let value = value.trim();
    let small = value.to_ascii_lowercase();
    match setting.takes {
        Takes::OnOff => match small.as_str() {
            "on" | "true" | "yes" => Ok("on".into()),
            "off" | "false" | "no" => Ok("off".into()),
            _ => Err(format!("terminal.{key} is on or off, not '{value}'.")),
        },
        Takes::Word(words) => match words.iter().find(|w| **w == small) {
            Some(word) => Ok((*word).to_string()),
            None => Err(format!("terminal.{key} is {}, not '{value}'.", either(words))),
        },
        Takes::Rows => match value.parse::<u32>() {
            Ok(n) if n <= MOST_ROWS => Ok(n.to_string()),
            _ => Err(format!("terminal.{key} is a number from 0 to {MOST_ROWS}, not '{value}'.")),
        },
        Takes::Theme if small == "auto" => Ok(small),
        Takes::Theme => theme(value, None, home).map(|_| value.to_string()),
    }
}

/// The words that the setting `key` takes. `None`: a number, or the name of a theme.
pub(crate) fn words(key: &str) -> Option<&'static [&'static str]> {
    match SETTINGS.iter().find(|s| s.name == key)?.takes {
        Takes::Word(words) => Some(words),
        Takes::OnOff => Some(&["on", "off"]),
        Takes::Rows | Takes::Theme => None,
    }
}

fn either(words: &[&str]) -> String {
    match words {
        [first @ .., last] if !first.is_empty() => format!("{} or {last}", first.join(", ")),
        _ => words.concat(),
    }
}

/// What the settings file says about the terminal. A value that cannot be used is told in
/// `mistakes`, and the usual one holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Wishes {
    values: Vec<(&'static str, String, bool)>,
    pub(crate) mistakes: Vec<String>,
}

impl Wishes {
    pub(crate) fn read(home: &Path, file: Option<&toml::Table>) -> Self {
        let mut mistakes = Vec::new();
        let there = file.and_then(|file| file.get("terminal")).and_then(toml::Value::as_table);
        let values = SETTINGS
            .iter()
            .map(|setting| {
                let raw = there.and_then(|t| t.get(setting.name)).map(|value| match value {
                    toml::Value::String(text) => text.clone(),
                    other => other.to_string(),
                });
                match raw.map(|raw| checked(setting.name, &raw, home)) {
                    Some(Ok(value)) => (setting.name, value, true),
                    Some(Err(why)) => {
                        mistakes.push(why);
                        (setting.name, setting.without.to_string(), false)
                    }
                    None => (setting.name, setting.without.to_string(), false),
                }
            })
            .collect();
        Self { values, mistakes }
    }

    /// The settings of this computer. A file that cannot be read is told by the command that
    /// needs it.
    pub(crate) fn here() -> Self {
        let file = std::fs::read_to_string(settings_path()).ok().and_then(|text| text.parse::<toml::Table>().ok());
        Self::read(&eva_data_dir(), file.as_ref())
    }

    /// Every setting: its whole name, its value, and whether the file says it.
    pub(crate) fn all(&self) -> impl Iterator<Item = (String, &str, bool)> {
        self.values.iter().map(|(name, value, set)| (format!("terminal.{name}"), value.as_str(), *set))
    }

    pub(crate) fn get(&self, key: &str) -> &str {
        self.values.iter().find(|(name, ..)| *name == key).map_or("", |(_, value, _)| value)
    }

    pub(crate) fn on(&self, key: &str) -> bool {
        self.get(key) == "on"
    }

    fn wish(&self) -> Wish {
        let motion = match self.get("motion") {
            "on" => Some(true),
            "off" => Some(false),
            _ => None,
        };
        Wish { motion, reader: self.on("screen_reader") }
    }

    fn signs(&self) -> Signs {
        if self.get("signs") == "ascii" { Signs::Ascii } else { Signs::known(env) }
    }

    /// The colours and signs on a terminal whose background is dark, light or not known.
    fn paint(&self, dark: Option<bool>) -> Paint {
        let theme = match self.get("theme") {
            "auto" => Theme::fitting(dark),
            // It was read a moment ago.
            name => theme(name, dark, &eva_data_dir()).unwrap_or_else(|_| Theme::fitting(dark)),
        };
        Paint::new(kept(theme), depth(env), self.signs()).with_links(eva_tui::supports_links(env))
    }
}

/// A theme lives as long as the program. There are never many.
fn kept(theme: Theme) -> &'static Theme {
    static KEPT: std::sync::Mutex<Vec<&'static Theme>> = std::sync::Mutex::new(Vec::new());
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    match kept.iter().find(|there| ***there == theme) {
        Some(there) => there,
        None => {
            let theme: &'static Theme = Box::leak(Box::new(theme));
            kept.push(theme);
            theme
        }
    }
}

/// A theme by its name: one of Eva's, or a file of the person.
pub(crate) fn theme(name: &str, dark: Option<bool>, home: &Path) -> Result<Theme, String> {
    if let Some(theme) = Theme::built_in(name, dark != Some(false)) {
        return Ok(theme);
    }
    let known = || {
        let mut all = Vec::with_capacity(THEMES.len() + 1);
        all.push("auto");
        all.extend_from_slice(&THEMES);
        either(&all)
    };
    if name.is_empty() || name.len() > NAME || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) {
        return Err(format!("There is no theme '{}'. Eva has {}.", eva_tui::clip(name, NAME), known()));
    }
    let path = home.join("themes").join(format!("{name}.toml"));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("There is no theme '{name}'. Eva has {}. A theme of your own is the file {}.", known(), path.display()));
        }
        Err(e) => return Err(format!("The theme {name} cannot be read: {e}")),
    };
    own_theme(name, &text, dark).map_err(|(line, why)| format!("The theme {name}.toml has a mistake in line {line}: {why}"))
}

/// Read a theme of the person. A mistake comes with the number of its line.
fn own_theme(name: &str, text: &str, dark: Option<bool>) -> Result<Theme, (usize, String)> {
    let line = |at: usize| text[..at.min(text.len())].matches('\n').count() + 1;
    let start = |item: &toml_edit::Item, key: Option<usize>| line(item.span().map(|s| s.start).or(key).unwrap_or(0));
    let document = toml_edit::ImDocument::parse(text)
        .map_err(|e| (line(e.span().map_or(0, |s| s.start)), e.message().lines().next().unwrap_or("this cannot be read").to_string()))?;
    let base = document.get("base");
    let mut theme = match base {
        None => Theme::fitting(dark),
        Some(item) => item
            .as_str()
            .and_then(|base| Theme::built_in(base, dark != Some(false)))
            .ok_or_else(|| (start(item, None), format!("base is one of {}.", either(&THEMES))))?,
    };
    theme.name = name.to_string();
    for (key, item) in document.iter().filter(|(key, _)| *key != "base") {
        if !COLOUR_NAMES.contains(&key) {
            return Err((start(item, None), format!("there is no colour {}. There are {}.", eva_tui::clip(key, 30), COLOUR_NAMES.join(", "))));
        }
        let colour = match item.as_integer() {
            Some(number) => u8::try_from(number).ok().map(Colour::Own),
            None => item.as_str().filter(|text| text.starts_with('#')).and_then(Colour::parse),
        };
        match colour {
            Some(colour) => theme.set(key, colour),
            None => return Err((start(item, None), format!("{key} is \"#rrggbb\" or a number from 0 to 255."))),
        };
    }
    Ok(theme)
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// What is known about the terminal of this program.
struct Here {
    dark: Option<bool>,
    together: bool,
}

static HERE: OnceLock<Here> = OnceLock::new();

/// Ask the terminal once, decide about motion, and give back the colours. Raw mode must be on.
pub(crate) fn meet(wishes: &Wishes) -> Paint {
    let here = HERE.get_or_init(|| {
        // An answer over a slow connection takes longer.
        let wait = if env("SSH_CONNECTION").is_some() { 600 } else { 200 };
        let known = ask_terminal(Duration::from_millis(wait));
        let wish = wishes.wish();
        let (motion, why) = decide(wish, env, crate::chat::at_terminal(), known.slow());
        set_motion((motion, why), wish.motion == Some(true));
        Here { dark: known.dark.or_else(|| dark_by_environment(env)), together: known.together }
    });
    wishes.paint(here.dark)
}

/// The colours for the first drawing, from what this terminal said the last time. Nothing is asked
/// here, and nothing is waited for.
pub(crate) fn at_first(wishes: &Wishes, looks: Option<Looks>) -> Paint {
    let wish = wishes.wish();
    set_motion(decide(wish, env, crate::chat::at_terminal(), false), wish.motion == Some(true));
    wishes.paint(looks.and_then(|looks| looks.dark).or_else(|| dark_by_environment(env)))
}

/// Put the terminal's answers to work, when they are there. They come once. `None` until then.
pub(crate) fn heard<K: Keys, W: Write>(screen: &mut Screen<K, W>, wishes: &Wishes) -> Option<Looks> {
    let known = answered()?;
    let slow = known.slow();
    let here = HERE.get_or_init(|| Here { dark: known.dark.or_else(|| dark_by_environment(env)), together: known.together });
    let wish = wishes.wish();
    let (motion, why) = decide(wish, env, crate::chat::at_terminal(), slow);
    set_motion((motion, why), wish.motion == Some(true));
    screen.set_motion(motion);
    screen.set_paint(wishes.paint(here.dark));
    screen.terminal(here.together, env("EVA_PAINT").as_deref() == Some("plain"));
    Some(Looks { dark: here.dark, together: here.together })
}

/// Let a screen look as the settings and this terminal want it. `folder` is the one that the title
/// names.
pub(crate) fn put_on<K: Keys, W: Write>(screen: &mut Screen<K, W>, wishes: &Wishes, folder: &Path, notices: bool) {
    let together = HERE.get().is_some_and(|here| here.together);
    screen.terminal(together, env("EVA_PAINT").as_deref() == Some("plain"));
    if screen.motion() != Motion::Words {
        let name = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        screen.tell_with(Tell::new(env, wishes.on("title").then_some(&name), notices && wishes.on("notify")));
    }
}

/// The person wants to read what the model thinks.
pub(crate) fn shows_thinking() -> bool {
    static SHOWS: OnceLock<bool> = OnceLock::new();
    *SHOWS.get_or_init(|| Wishes::here().on("thinking"))
}

/// The person wants a small chart under tables of numbers.
pub(crate) fn shows_charts() -> bool {
    Wishes::here().on("charts")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InlineImages {
    Off,
    /// Compatible terminal, and the person hasn't expressed a preference.
    Offer,
    On(ImageProtocol),
}

impl InlineImages {
    fn protocol(self) -> Option<ImageProtocol> {
        if let Self::On(protocol) = self { Some(protocol) } else { None }
    }
}

/// Only an explicit opt-in on a compatible terminal can enable graphics.
pub(crate) fn inline_images(paint: Paint, motion: Motion) -> Option<ImageProtocol> {
    turn_images(paint, motion).protocol()
}

pub(crate) fn turn_images(paint: Paint, motion: Motion) -> InlineImages {
    inline_images_with(env, crate::chat::at_terminal(), paint, motion, Wishes::here().on("screen_reader"))
}

pub(crate) fn inline_images_with(
    lookup: impl Fn(&str) -> Option<String>,
    at_terminal: bool,
    paint: Paint,
    motion: Motion,
    screen_reader: bool,
) -> InlineImages {
    let has = |name: &str| lookup(name).is_some_and(|v| !v.is_empty());
    let flag_on = |name: &str| lookup(name).is_some_and(|v| !v.is_empty() && v != "0");
    if !at_terminal
        || matches!(paint.depth(), Depth::Plain | Depth::None)
        || motion == Motion::Words
        || screen_reader
        || has("NO_COLOR")
        || flag_on("EVA_SCREEN_READER")
        || flag_on("CI")
        || lookup("EVA_PAINT").as_deref() == Some("plain")
    {
        return InlineImages::Off;
    }
    if has("TMUX")
        || has("STY")
        || has("ZELLIJ")
        || has("ZELLIJ_SESSION_NAME")
        || has("SSH_CONNECTION")
        || has("SSH_CLIENT")
        || has("SSH_TTY")
    {
        return InlineImages::Off;
    }
    let term = lookup("TERM").unwrap_or_default().to_ascii_lowercase();
    if term == "dumb"
        || term == "linux"
        || term.starts_with("tmux")
        || term.starts_with("screen")
        || (!cfg!(windows) && term.is_empty())
    {
        return InlineImages::Off;
    }
    let program = lookup("TERM_PROGRAM").unwrap_or_default().to_ascii_lowercase();
    let protocol = if term == "xterm-kitty"
        || program == "kitty"
        || (program.is_empty() && has("KITTY_WINDOW_ID"))
        || term == "xterm-ghostty"
        || program == "ghostty"
        || (program.is_empty() && has("GHOSTTY_RESOURCES_DIR"))
    {
        ImageProtocol::Kitty
    } else if program == "iterm.app" || program == "wezterm" {
        ImageProtocol::Iterm
    } else {
        return InlineImages::Off;
    };
    match lookup("EVA_INLINE_IMAGES").as_deref() {
        Some("1") => InlineImages::On(protocol),
        None => InlineImages::Offer,
        _ => InlineImages::Off,
    }
}

/// The colours for a command that prints and moves on. The terminal is not asked, so its own
/// sixteen colours are used unless a theme was chosen.
pub(crate) fn printed(at_terminal: bool) -> Paint {
    if !eva_tui::colour_on(at_terminal) && !(at_terminal && eva_tui::fancy_terminal()) {
        return Paint::PLAIN;
    }
    Wishes::here().paint(dark_by_environment(env))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wishes(text: &str) -> Wishes {
        Wishes::read(Path::new("/nowhere"), Some(&text.parse().unwrap()))
    }

    #[test]
    fn settings_are_checked_and_a_mistake_keeps_the_usual_value() {
        assert_eq!(NAMES.map(|n| key(n).unwrap()), SETTINGS.map(|s| s.name));
        let nothing = Wishes::read(Path::new("/nowhere"), None);
        assert!(nothing.mistakes.is_empty() && nothing.on("art") && nothing.on("charts") && nothing.on("chat_names") && !nothing.on("thinking") && nothing.get("diff_rows") == "12");
        let some = wishes("[terminal]\nmotion = \"off\"\nscreen_reader = true\nart = \"off\"\ncharts = \"off\"\nchat_names = \"off\"\ndiff_rows = 30\nsigns = \"stars\"\ntitle = 3");
        assert_eq!(some.wish(), Wish { motion: Some(false), reader: true });
        assert!(!some.on("art") && !some.on("charts") && !some.on("chat_names") && some.on("title") && some.get("diff_rows") == "30" && some.get("signs") == "auto");
        assert_eq!(some.mistakes, ["terminal.signs is auto or ascii, not 'stars'.", "terminal.title is on or off, not '3'."]);
        assert!(checked("diff_rows", "201", Path::new("/nowhere")).is_err());
        assert!(checked("theme", "night", Path::new("/nowhere")).is_ok() && checked("theme", "../x", Path::new("/nowhere")).is_err());
    }

    #[test]
    fn a_theme_of_the_person_names_its_mistake_by_line() {
        let good = own_theme("harbour", "# mine\nbase = \"night\"\naccent = \"#7AA2F7\"\nwarn = 214\n", None).unwrap();
        assert_eq!((good.name.as_str(), good.accent, good.warn), ("harbour", Colour::parse("#7AA2F7").unwrap(), Colour::Own(214)));
        assert_eq!(good.ok, Theme::built_in("night", true).unwrap().ok, "the rest comes from the base");
        for (text, line, words) in [
            ("base = \"night\"\naccent = \"blue\"", 2, "accent is \"#rrggbb\""),
            ("base = \"day\"", 1, "base is one of night"),
            ("\n\nborder = 3", 3, "there is no colour border"),
            ("ok = 300", 1, "0 to 255"),
            ("ok = 3\nwarn =", 2, ""),
        ] {
            let (at, why) = own_theme("mine", text, None).unwrap_err();
            assert!(at == line && why.contains(words) && !why.contains('\n'), "{text:?}: {at} {why}");
        }
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("themes")).unwrap();
        std::fs::write(home.path().join("themes/mine.toml"), "ok = \"x\"").unwrap();
        assert_eq!(theme("mine", None, home.path()).unwrap_err(), "The theme mine.toml has a mistake in line 1: ok is \"#rrggbb\" or a number from 0 to 255.");
        assert!(theme("other", None, home.path()).unwrap_err().starts_with("There is no theme 'other'. Eva has auto, night, paper"));
    }

    #[test]
    fn unknown_theme_names_auto() {
        let home = tempfile::tempdir().unwrap();
        for bad in ["bogus", "../x"] {
            let err = theme(bad, None, home.path()).unwrap_err();
            assert!(err.contains("auto"), "{bad}: {err}");
        }
    }

    #[test]
    fn inline_images_detection_requires_opt_in_tty_colour_and_compatible_terminal() {
        let mode = |pairs: &[(&str, &str)], at_tty: bool, paint: Paint, motion: Motion, reader: bool| {
            inline_images_with(
                |name| pairs.iter().rev().find(|(k, _)| *k == name).map(|(_, v)| (*v).to_string()),
                at_tty,
                paint,
                motion,
                reader,
            )
        };
        let check = |pairs: &[(&str, &str)], at_tty, paint, motion, reader| mode(pairs, at_tty, paint, motion, reader).protocol();
        let color = Paint::basic(true);
        let no_color = Paint::new(color.theme(), Depth::None, Signs::Full);

        // Compatible terminals when opted in.
        assert_eq!(check(&[("EVA_INLINE_IMAGES", "1"), ("TERM", "xterm-256color"), ("TERM_PROGRAM", "iTerm.app")], true, color, Motion::Full, false), Some(ImageProtocol::Iterm));
        assert_eq!(check(&[("EVA_INLINE_IMAGES", "1"), ("TERM", "xterm-256color"), ("TERM_PROGRAM", "WezTerm")], true, color, Motion::Full, false), Some(ImageProtocol::Iterm));
        assert_eq!(check(&[("EVA_INLINE_IMAGES", "1"), ("TERM", "xterm-kitty")], true, color, Motion::Full, false), Some(ImageProtocol::Kitty));
        assert_eq!(check(&[("EVA_INLINE_IMAGES", "1"), ("TERM", "xterm-256color"), ("TERM_PROGRAM", "ghostty")], true, color, Motion::Full, false), Some(ImageProtocol::Kitty));
        assert_eq!(check(&[("EVA_INLINE_IMAGES", "1"), ("TERM", "xterm-ghostty")], true, color, Motion::Full, false), Some(ImageProtocol::Kitty));
        assert_eq!(check(&[("EVA_INLINE_IMAGES", "1"), ("TERM", "xterm-256color"), ("KITTY_WINDOW_ID", "1")], true, color, Motion::Still, false), Some(ImageProtocol::Kitty));

        // Opt-in missing or wrong value.
        let kitty = [("TERM", "xterm-kitty")];
        assert_eq!(mode(&kitty, true, color, Motion::Full, false), InlineImages::Offer);
        assert_eq!(mode(&kitty, true, color, Motion::Words, false), InlineImages::Off);
        assert_eq!(mode(&kitty, true, color, Motion::Full, true), InlineImages::Off);
        assert_eq!(mode(&kitty, true, Paint::PLAIN, Motion::Full, false), InlineImages::Off);
        assert_eq!(mode(&[("TERM", "xterm-kitty"), ("EVA_INLINE_IMAGES", "0")], true, color, Motion::Full, false), InlineImages::Off);
        assert_eq!(check(&[("TERM", "xterm-kitty")], true, color, Motion::Full, false), None);
        assert_eq!(check(&[("EVA_INLINE_IMAGES", "0"), ("TERM", "xterm-kitty")], true, color, Motion::Full, false), None);
        assert_eq!(check(&[("EVA_INLINE_IMAGES", "true"), ("TERM", "xterm-kitty")], true, color, Motion::Full, false), None);

        // Non-TTY, plain, NO_COLOR, words, screen reader.
        let iterm = [("EVA_INLINE_IMAGES", "1"), ("TERM", "xterm-256color"), ("TERM_PROGRAM", "iTerm.app")];
        assert_eq!(check(&iterm, false, color, Motion::Full, false), None);
        assert_eq!(check(&iterm, true, Paint::PLAIN, Motion::Full, false), None);
        assert_eq!(check(&iterm, true, no_color, Motion::Full, false), None);
        assert_eq!(check(&iterm, true, color, Motion::Words, false), None);
        assert_eq!(check(&iterm, true, color, Motion::Full, true), None);

        // Multiplexers, SSH, NO_COLOR, plain, screen reader, CI, dumb/unsupported terminals.
        for extra in [
            ("TMUX", "/tmp/tmux-1000/default,1,0"),
            ("STY", "1234.pts-0.host"),
            ("ZELLIJ", "0"),
            ("ZELLIJ_SESSION_NAME", "demo"),
            ("SSH_CONNECTION", "192.0.2.1 12345 192.0.2.2 22"),
            ("SSH_CLIENT", "192.0.2.1 12345 22"),
            ("SSH_TTY", "/dev/pts/1"),
            ("NO_COLOR", "1"),
            ("EVA_PAINT", "plain"),
            ("EVA_SCREEN_READER", "1"),
            ("CI", "1"),
            ("TERM", "screen-256color"),
            ("TERM", "tmux-256color"),
            ("TERM", "dumb"),
            ("TERM_PROGRAM", "Apple_Terminal"),
            ("TERM_PROGRAM", "vscode"),
        ] {
            let mut env_pairs = iterm.to_vec();
            env_pairs.push(extra);
            assert_eq!(check(&env_pairs, true, color, Motion::Full, false), None, "must decline {extra:?}");
            assert_eq!(mode(&env_pairs[1..], true, color, Motion::Full, false), InlineImages::Off, "no hint for {extra:?}");
        }
    }
}

//! Live state for the "/" menu (filled from already-known facts, never waiting) and one-line
//! pointers for common commands that live elsewhere (`/update`, `/voice`, `/vim`, `/signout`).

use super::facts::Facts;
use crate::front::models;
use eva_tui::count;
use eva_tui::panels::{StepKind, StepState};
#[cfg(feature = "full")]
use eva_tui::Editor;
use std::collections::HashSet;

/// Snapshot of what is already known in memory for the "/" menu. Building it never blocks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MenuState {
    pub(crate) model: String,
    pub(crate) effort: String,
    pub(crate) mode: String,
    pub(crate) context_percent: Option<u64>,
    pub(crate) changed_files: usize,
    pub(crate) goal: String,
    pub(crate) title: String,
    pub(crate) helpers_running: usize,
    pub(crate) helpers_total: usize,
    pub(crate) skills: Option<usize>,
    pub(crate) tokens: Option<(u64, u64)>,
    pub(crate) theme: String,
    pub(crate) plugins: Option<usize>,
    pub(crate) queue: usize,
}

impl MenuState {
    /// Build a snapshot from `facts`, the active theme name, and how many messages wait.
    pub(crate) fn from_facts(facts: &Facts, theme: &str, queue: usize) -> Self {
        let gauges = &facts.gauges;
        let model = if facts.model.is_empty() { gauges.model.as_deref().unwrap_or("") } else { &facts.model };
        let model = if model == models::NONE || model.ends_with(" cannot answer now") { "" } else { model };
        let effort = Some(facts.effort.as_str())
            .filter(|e| !e.is_empty() && *e != "default")
            .or_else(|| gauges.effort.as_deref().filter(|e| !e.is_empty() && *e != "default"))
            .unwrap_or("");
        let context_percent = gauges.context.as_ref().filter(|c| c.room > 0 && c.used > 0).map(|c| {
            (((u128::from(c.used) * 100 + u128::from(c.room) / 2) / u128::from(c.room)) as u64).min(100)
        });
        let changed_files = facts
            .steps
            .iter()
            .filter(|s| s.kind == StepKind::Change && s.state == StepState::Done)
            .filter_map(|s| s.path.as_deref().filter(|p| !p.is_empty()))
            .collect::<HashSet<_>>()
            .len();
        let helpers_total = facts.all_helpers().len();
        let tokens = (gauges.tokens.requests > 0).then_some((gauges.tokens.read, gauges.tokens.written));
        Self {
            model: model.to_string(),
            effort: effort.to_string(),
            mode: facts.allowed.words.clone(),
            context_percent,
            changed_files,
            goal: facts.goal.clone(),
            title: facts.title.clone(),
            helpers_running: facts.helpers,
            helpers_total,
            skills: facts.skills,
            tokens,
            theme: theme.to_string(),
            plugins: facts.plugins,
            queue,
        }
    }

    /// The state string for one command name, or `None` when nothing is known yet.
    pub(crate) fn value(&self, name: &str) -> Option<String> {
        match name {
            "model" if !self.model.is_empty() => Some(if self.effort.is_empty() {
                self.model.clone()
            } else {
                format!("{} · {}", self.model, self.effort)
            }),
            "effort" => Some(if self.effort.is_empty() { "model's own".into() } else { self.effort.clone() }),
            "mode" if !self.mode.is_empty() => Some(self.mode.clone()),
            "compact" | "context" => self.context_percent.map(|p| format!("{p}% used")),
            "undo" | "diff" if self.changed_files > 0 => Some(if self.changed_files == 1 {
                "1 file changed".into()
            } else {
                format!("{} files changed", self.changed_files)
            }),
            "goal" if !self.goal.is_empty() => Some(self.goal.clone()),
            "rename" if !self.title.is_empty() => Some(self.title.clone()),
            "helpers" if self.helpers_running > 0 => Some(format!("{} running", self.helpers_running)),
            "helpers" if self.helpers_total > 0 => Some(if self.helpers_total == 1 {
                "1 helper".into()
            } else {
                format!("{} helpers", self.helpers_total)
            }),
            "skills" => self.skills.filter(|&n| n > 0).map(|n| if n == 1 { "1 skill".into() } else { format!("{n} skills") }),
            "usage" => self.tokens.map(|(read, written)| format!("{} in · {} out", count(read), count(written))),
            "theme" if !self.theme.is_empty() => Some(self.theme.clone()),
            "plugins" => self.plugins.filter(|&n| n > 0).map(|n| format!("{n} ready")),
            "queue" if self.queue > 0 => Some(if self.queue == 1 { "1 waits".into() } else { format!("{} wait", self.queue) }),
            _ => None,
        }
    }

    #[cfg(feature = "full")]
    /// Fill the live state of every command currently offered in `editor`.
    pub(crate) fn apply(&self, editor: &mut Editor) {
        editor.set_states(|name| self.value(name));
    }
}

/// One-line answer for common "/" words that are not commands in Eva, saying what to use instead.
pub(crate) fn instead(word: &str) -> Option<&'static str> {
    match word.to_ascii_lowercase().as_str() {
        "update" | "upgrade" => Some("Run eva update in your shell to check for a newer version."),
        #[cfg(feature = "full")]
        "voice" | "speak" | "dictate" => Some("Speak in the web app (/web), or run eva voice in your shell to set it up."),
        #[cfg(not(feature = "full"))]
        "voice" | "speak" | "dictate" => Some("Speaking is in the web app of the full Eva workspace, not in this terminal alone."),
        "vim" | "vi" => Some("There is no Vim mode here. Press Ctrl+G to write in your own editor (VISUAL or EDITOR)."),
        "signout" | "sign-out" => Some("Use /logout to sign out or remove a saved key."),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asking_off::Allowed;
    use eva_turns::gauges::{Context, Gauges, Tokens};

    #[test]
    fn menu_state_fills_every_live_command_from_known_facts() {
        let mut facts = Facts {
            model: "Muse on the 5090".into(),
            effort: "medium".into(),
            title: "Fix tests".into(),
            goal: "All tests pass".into(),
            allowed: Allowed { words: "Smart".into(), all: false },
            gauges: Gauges {
                context: Some(Context { used: 29_000, room: 100_000, window: 128_000, about: false, ..Context::default() }),
                tokens: Tokens { read: 119_000, reused: 0, written: 8_000, requests: 4 },
                ..Gauges::default()
            },
            ..Facts::default()
        };
        facts.did(eva_tui::panels::Step {
            kind: StepKind::Change,
            path: Some("src/a.rs".into()),
            ..eva_tui::panels::Step::said("s1", StepState::Done, "Changed src/a.rs")
        });
        facts.did(eva_tui::panels::Step {
            kind: StepKind::Change,
            path: Some("src/b.rs".into()),
            ..eva_tui::panels::Step::said("s2", StepState::Done, "Changed src/b.rs")
        });
        let mut state = MenuState::from_facts(&facts, "dark", 2);
        state.skills = Some(56);
        state.plugins = Some(3);

        assert_eq!(state.value("model").as_deref(), Some("Muse on the 5090 · medium"));
        assert_eq!(state.value("effort").as_deref(), Some("medium"));
        assert_eq!(state.value("mode").as_deref(), Some("Smart"));
        assert_eq!(state.value("compact").as_deref(), Some("29% used"));
        assert_eq!(state.value("context").as_deref(), Some("29% used"));
        assert_eq!(state.value("undo").as_deref(), Some("2 files changed"));
        assert_eq!(state.value("diff").as_deref(), Some("2 files changed"));
        assert_eq!(state.value("goal").as_deref(), Some("All tests pass"));
        assert_eq!(state.value("rename").as_deref(), Some("Fix tests"));
        assert_eq!(state.value("skills").as_deref(), Some("56 skills"));
        assert_eq!(state.value("usage").as_deref(), Some("119k in · 8k out"));
        assert_eq!(state.value("theme").as_deref(), Some("dark"));
        assert_eq!(state.value("plugins").as_deref(), Some("3 ready"));
        assert_eq!(state.value("queue").as_deref(), Some("2 wait"));
        assert_eq!(state.value("help"), None);

        // /effort always shows its state, falling back to "model's own" when unset or "default".
        let empty = MenuState::from_facts(&Facts::default(), "", 0);
        assert_eq!(empty.value("effort").as_deref(), Some("model's own"));
        for name in ["model", "mode", "compact", "context", "undo", "diff", "goal", "rename", "helpers", "skills", "usage", "theme", "plugins", "queue"] {
            assert_eq!(empty.value(name), None, "{name}");
        }
        let default_effort = MenuState::from_facts(&Facts { effort: "default".into(), ..Facts::default() }, "", 0);
        assert_eq!(default_effort.value("effort").as_deref(), Some("model's own"));

        let one = MenuState { skills: Some(1), queue: 1, changed_files: 1, helpers_total: 1, ..MenuState::default() };
        assert_eq!(one.value("skills").as_deref(), Some("1 skill"));
        assert_eq!(one.value("queue").as_deref(), Some("1 waits"));
        assert_eq!(one.value("undo").as_deref(), Some("1 file changed"));
        assert_eq!(one.value("helpers").as_deref(), Some("1 helper"));
    }

    #[test]
    fn common_missing_commands_point_to_what_to_use_instead() {
        assert!(instead("update").unwrap().contains("eva update"));
        assert!(instead("voice").unwrap().contains("web app"));
        assert!(instead("vim").unwrap().contains("Ctrl+G"));
        assert_eq!(instead("logout"), None);
        for alias in ["signout", "sign-out"] {
            assert!(instead(alias).unwrap().contains("/logout"));
        }
        assert_eq!(instead("banana"), None);
    }

    #[test]
    fn screen_shows_key_card_no_color_ascii_words_mode_and_redirects() {
        use crate::chat::commands::{commands_for, Surface};
        use crate::chat::say_unknown;
        use eva_tui::testing::{Paper, Script, Term};
        use eva_tui::{Depth, Editor, Motion, Paint, Screen, Signs};

        let cmds = commands_for(Surface::Local);
        // NO_COLOR + ASCII signs + 80x24: ? card renders cleanly without escape colour codes or Unicode signs.
        let paper = Paper::default();
        let paint = Paint::new(Paint::PLAIN.theme(), Depth::None, Signs::Ascii);
        let mut screen = Screen::new(Script::new().sized(80, 24), paper.clone(), paint, Editor::new(Vec::new(), &cmds));
        let framed = eva_tui::keymap::card(&cmds, false, false, screen.size().0);
        let fallback = eva_tui::keymap::card_plain(&cmds, false, false, screen.columns());
        screen.show_card(framed, fallback).unwrap();
        assert!(screen.card_open());
        let mut term = Term::new(80, 24);
        term.feed(paper.text().as_bytes());
        let shown = term.all().join("\n");
        assert!(shown.contains("+- Keys -") && shown.contains("Write") && shown.contains("While Eva works") && shown.contains("Look") && shown.contains("/keys all shortcuts - Esc close"), "{shown}");

        // Motion::Words prints the plain single-column card and say_unknown prints one-line redirects.
        let paper = Paper::default();
        let mut screen = Screen::new(Script::new().sized(80, 24), paper.clone(), Paint::PLAIN, Editor::new(Vec::new(), &cmds));
        screen.set_motion(Motion::Words);
        let framed = eva_tui::keymap::card(&cmds, false, false, screen.size().0);
        let fallback = eva_tui::keymap::card_plain(&cmds, false, false, screen.columns());
        screen.show_card(framed, fallback).unwrap();
        assert!(!screen.card_open(), "Motion::Words prints instead of holding an overlay card");
        assert!(cmds.iter().any(|command| command.name == "logout"));
        for missing in ["update", "voice", "vim", "signout"] {
            say_unknown(&mut screen, &cmds, missing).unwrap();
        }
        let text = paper.text();
        assert!(text.contains("/keys all shortcuts"), "{text}");
        assert!(!text.contains("There is no /update") && text.contains("eva update"), "{text}");
        assert!(!text.contains("There is no /voice") && text.contains("web app"), "{text}");
        assert!(text.contains("Ctrl+G"), "{text}");
        assert!(text.contains("Use /logout") && !text.contains("There is no /signout"), "{text}");
    }
}

//! `eva level`: show or change the safety level, the computer-wide ceiling on how much Eva may do
//! without asking (Safe, Balanced, Turbo).
//!
//! This command runs on the computer, so it may raise the level. Turbo also needs the
//! confirmation phrase typed out (`turbo`): at a terminal it is asked for; without a terminal it
//! must come in `--confirm turbo`. `--yes` is never enough for Turbo.

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;

use clap::Args;
use eva_worklevel::{SetFrom, WorkLevel, TURBO_CONFIRM_PHRASE};

use crate::{emit_error, out_line, print_json, Style};

#[derive(Args)]
pub(crate) struct LevelArgs {
    /// The level to switch to: safe, balanced or turbo. Leave out to show the current level.
    pub(crate) level: Option<String>,

    /// Confirmation phrase for Turbo when there is no terminal to type it in: `--confirm turbo`.
    #[arg(long, value_name = "PHRASE")]
    pub(crate) confirm: Option<String>,

    /// Not accepted for Turbo: Turbo needs the phrase typed out.
    #[arg(long, hide = true)]
    pub(crate) yes: bool,
}

/// The sentence used when Turbo is asked for without its phrase.
pub(crate) const TURBO_NEEDS_PHRASE: &str = "Turbo needs the word `turbo` typed at this computer. Run `eva level turbo` in a terminal, or pass `--confirm turbo`.";

/// For what an agent may have cut loose from itself.
pub(crate) const NOBODY_ASKS: &str = "The level was not changed. Eva sees nobody who asks for this. Run it in a terminal.";

pub(crate) fn run_level(args: LevelArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    let home = crate::base::resolve_eva_home();
    // A raise needs a person at the computer: refused when Eva itself started this command (a
    // worker, a chat command or a check), whatever phrase or flag it brings.
    if let Some(to) = args.level.as_deref().and_then(|raw| WorkLevel::parse(raw).ok()) {
        let from = eva_worklevel::load(&home).level;
        // Lowering it is free, so nobody has to be asked, and it also works when Eva does not answer.
        if let Some(msg) = eva_worklevel::worker_raise_refusal(from, to, to > from && crate::asking_off::started_by_eva()) {
            return emit_error(&msg, json, 2);
        }
        if to > from && crate::asking_off::nobody_asks() {
            return emit_error(NOBODY_ASKS, json, 2);
        }
    }
    let stdin = io::stdin();
    let is_tty = stdin.is_terminal();
    let mut reader = stdin.lock();
    run_level_with(&home, args, json, is_tty, &mut reader, style)
}

pub(crate) fn run_level_with<R: BufRead>(
    home: &Path,
    args: LevelArgs,
    json: bool,
    is_tty: bool,
    reader: &mut R,
    style: &Style,
) -> io::Result<ExitCode> {
    let Some(raw) = args.level.as_deref() else {
        return show(home, json, style);
    };
    let to = match WorkLevel::parse(raw) {
        Ok(l) => l,
        Err(msg) => return emit_error(&msg, json, 2),
    };
    let before = match eva_worklevel::read(home) {
        Ok(c) => c,
        // A broken file counts as Safe; setting the level writes a good one.
        Err(_) => eva_worklevel::load(home),
    };
    if to == WorkLevel::Turbo && before.level != WorkLevel::Turbo {
        if !json {
            for line in turbo_explanation() {
                out_line(&line)?;
            }
            out_line("")?;
        }
        if let Err(msg) = confirm_turbo(args.confirm.as_deref(), args.yes, is_tty, reader) {
            return emit_error(&msg, json, 2);
        }
    } else if args.confirm.is_some() && to != WorkLevel::Turbo {
        return emit_error("`--confirm` is only used with `eva level turbo`.", json, 2);
    }
    let changed = match eva_worklevel::set(home, to, SetFrom::Computer) {
        Ok(entry) => entry.is_some(),
        Err(e) => return emit_error(&e.to_string(), json, 1),
    };
    if json {
        let mut body = eva_worklevel::status_json(home);
        body["changed"] = serde_json::json!(changed);
        return print_json(&body);
    }
    if changed {
        out_line(&format!(
            "This computer is now at the {} level: {}",
            to.title(),
            tagline(to)
        ))?;
    } else {
        out_line(&format!(
            "This computer is already at the {} level: {}",
            to.title(),
            tagline(to)
        ))?;
    }
    out_line(summary(to))?;
    if to == WorkLevel::Turbo {
        out_line(&style.yellow(
            "Lower it again from here or from any app: eva level balanced (or eva level safe).",
        ))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn show(home: &Path, json: bool, style: &Style) -> io::Result<ExitCode> {
    if json {
        return print_json(&eva_worklevel::status_json(home));
    }
    let broken = eva_worklevel::read(home).err();
    let current = eva_worklevel::load(home);
    // A new install begins with the first command that keeps something.
    let level = if current.set_at.is_none() && broken.is_none() { eva_worklevel::usual(home) } else { current.level };
    out_line(&format!("Safety level: {} — {}", level.title(), tagline(level)))?;
    out_line(summary(level))?;
    if let Some(msg) = broken {
        out_line(&style.yellow(&msg))?;
    }
    #[cfg(feature = "full")]
    for_workers(level)?;
    out_line("")?;
    match (&current.set_at, current.set_from) {
        (Some(at), Some(from)) => out_line(&format!("Set {} at {at}.", from.plain()))?,
        _ if level != current.level => out_line(&format!("Not set yet: a new Eva starts at {}.", level.title()))?,
        _ => out_line("Never set: Eva stays at Safe.")?,
    }
    let history = eva_worklevel::history(home, 5);
    if !history.is_empty() {
        out_line("Recent changes:")?;
        for h in &history {
            out_line(&format!(
                "  {}  {} -> {}  ({})",
                h.at,
                h.from.title(),
                h.to.title(),
                h.set_from.plain()
            ))?;
        }
    }
    out_line("")?;
    out_line("Change it at this computer: eva level safe | eva level balanced | eva level turbo")?;
    #[cfg(feature = "full")]
    out_line("Lowering also works from the web app and the phone; raising only works here.")?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(feature = "full")]
fn for_workers(level: WorkLevel) -> io::Result<()> {
    out_line("")?;
    out_line("Without asking:")?;
    for item in level.without_asking() {
        out_line(&format!("  - {item}"))?;
    }
    if !level.asks_first().is_empty() {
        out_line("Stops and asks first:")?;
        for item in level.asks_first() {
            out_line(&format!("  - {item}"))?;
        }
    }
    out_line("What this level cannot promise:")?;
    for item in level.limits() {
        out_line(&format!("  - {item}"))?;
    }
    out_line(&format!("Factory levels allowed: {}", level.factory_levels().join(", ")))
}

#[cfg(feature = "full")]
pub(crate) fn tagline(level: WorkLevel) -> &'static str {
    level.tagline()
}

/// One short sentence. The agent alone has conversations in a folder and no workers.
#[cfg(not(feature = "full"))]
pub(crate) fn tagline(level: WorkLevel) -> &'static str {
    match level {
        WorkLevel::Safe => "Eva asks first.",
        WorkLevel::Balanced => "Eva works, and asks before risky steps.",
        WorkLevel::Turbo => "Eva works, and `--allow all` ends every question.",
    }
}

#[cfg(feature = "full")]
pub(crate) fn summary(level: WorkLevel) -> &'static str {
    level.summary()
}

/// What the level means, in plain words.
#[cfg(not(feature = "full"))]
pub(crate) fn summary(level: WorkLevel) -> &'static str {
    match level {
        WorkLevel::Safe => "Eva reads the project and asks before each change of a file and each command.",
        WorkLevel::Balanced => "In a project Eva edits files and runs tests alone. In Smart she runs harmless commands too and asks before risky steps (a push, installing packages, deleting outside the project). There is no sandbox: commands run with your rights.",
        WorkLevel::Turbo => "Conversations start as at Balanced. With `--allow all` Eva runs any command your account can run, including deleting files anywhere you can. Use a spare machine or a container for that.",
    }
}

#[cfg(feature = "full")]
fn limits_of_turbo() -> Vec<String> {
    let t = WorkLevel::Turbo;
    let mut lines = vec!["Without asking:".to_string()];
    lines.extend(t.without_asking().iter().map(|s| format!("  - {s}")));
    lines.push("What Turbo cannot promise:".to_string());
    lines.extend(t.limits().iter().map(|s| format!("  - {s}")));
    lines
}

/// What Turbo means, printed before asking for the phrase.
pub(crate) fn turbo_explanation() -> Vec<String> {
    let t = WorkLevel::Turbo;
    let lines = vec![format!("Turbo: {}", tagline(t)), summary(t).to_string()];
    #[cfg(feature = "full")]
    let lines = [lines, limits_of_turbo()].concat();
    lines
}

/// Check the Turbo confirmation: the phrase from `--confirm`, or typed at a terminal.
pub(crate) fn confirm_turbo<R: BufRead>(
    given: Option<&str>,
    yes: bool,
    is_tty: bool,
    reader: &mut R,
) -> Result<(), String> {
    if let Some(phrase) = given {
        return if phrase.trim() == TURBO_CONFIRM_PHRASE {
            Ok(())
        } else {
            Err(format!(
                "The confirmation phrase for Turbo is `{TURBO_CONFIRM_PHRASE}`; the level was not changed."
            ))
        };
    }
    if yes && !is_tty {
        return Err(format!("`--yes` is not enough for Turbo. {TURBO_NEEDS_PHRASE}"));
    }
    if !is_tty {
        return Err(TURBO_NEEDS_PHRASE.to_string());
    }
    let mut err = io::stderr();
    let _ = write!(
        err,
        "Type {TURBO_CONFIRM_PHRASE} to let Eva work on this computer without ever asking: "
    );
    let _ = err.flush();
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("Could not read the confirmation: {e}"))?;
    if line.trim() == TURBO_CONFIRM_PHRASE {
        Ok(())
    } else {
        Err("Turbo was not switched on: the word `turbo` was not typed.".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Cursor;
    use std::path::PathBuf;

    struct TempHome(PathBuf);
    impl TempHome {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "eva-level-cmd-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default()
            ));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn args(level: Option<&str>, confirm: Option<&str>, yes: bool) -> LevelArgs {
        LevelArgs {
            level: level.map(str::to_string),
            confirm: confirm.map(str::to_string),
            yes,
        }
    }

    fn style() -> Style {
        Style { color: false }
    }

    #[test]
    fn level_command_raises_lowers_and_records_history() {
        let home = TempHome::new("raise-lower");
        let mut empty = Cursor::new(b"");
        let code = run_level_with(&home.0, args(Some("balanced"), None, false), true, false, &mut empty, &style()).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(eva_worklevel::current_level(&home.0), WorkLevel::Balanced);
        let code = run_level_with(&home.0, args(Some("safe"), None, false), true, false, &mut empty, &style()).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let hist = eva_worklevel::history(&home.0, 10);
        assert_eq!(hist.len(), 2);
        assert_eq!(hist[0].to, WorkLevel::Safe);
        assert_eq!(hist[0].set_from, SetFrom::Computer);
        // Unknown words are refused.
        let code = run_level_with(&home.0, args(Some("loose"), None, false), true, false, &mut empty, &style()).unwrap();
        assert_eq!(code, ExitCode::from(2));
    }

    #[test]
    fn turbo_needs_the_typed_phrase_and_never_takes_yes() {
        let home = TempHome::new("turbo");
        // No terminal and no phrase: refused.
        let mut empty = Cursor::new(b"");
        let code = run_level_with(&home.0, args(Some("turbo"), None, false), true, false, &mut empty, &style()).unwrap();
        assert_eq!(code, ExitCode::from(2));
        // --yes is not enough.
        let code = run_level_with(&home.0, args(Some("turbo"), None, true), true, false, &mut empty, &style()).unwrap();
        assert_eq!(code, ExitCode::from(2));
        // A wrong phrase is refused.
        let code = run_level_with(&home.0, args(Some("turbo"), Some("yes"), false), true, false, &mut empty, &style()).unwrap();
        assert_eq!(code, ExitCode::from(2));
        assert_eq!(eva_worklevel::current_level(&home.0), WorkLevel::Safe);
        // At a terminal, typing something else is refused; typing `turbo` switches it on.
        let mut wrong = Cursor::new(b"y\n");
        let code = run_level_with(&home.0, args(Some("turbo"), None, false), true, true, &mut wrong, &style()).unwrap();
        assert_eq!(code, ExitCode::from(2));
        let mut typed = Cursor::new(b"turbo\n");
        let code = run_level_with(&home.0, args(Some("turbo"), None, false), true, true, &mut typed, &style()).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(eva_worklevel::current_level(&home.0), WorkLevel::Turbo);
        // The explicit phrase works without a terminal.
        eva_worklevel::set(&home.0, WorkLevel::Safe, SetFrom::Computer).unwrap();
        let code = run_level_with(&home.0, args(Some("turbo"), Some("turbo"), false), true, false, &mut empty, &style()).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(eva_worklevel::current_level(&home.0), WorkLevel::Turbo);
    }

    #[test]
    fn turbo_explanation_says_what_it_means() {
        let text = turbo_explanation().join("\n");
        #[cfg(feature = "full")]
        assert!(text.contains("Workers can change or delete files without asking."));
        #[cfg(feature = "full")]
        assert!(text.contains("Work sessions and Chat still follow their own approval rules."));
        assert!(text.contains("including deleting files anywhere you can"));
        assert!(text.contains("spare machine or a container"));
    }
}

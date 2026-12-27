//! `eva trust`: whether the programs that a folder brings may run by themselves.
use crate::{emit_error, eva_data_dir, out_line, print_json};
use clap::{Args, Subcommand};
use eva_trust::{Question, Standing, Tool, LATER, NO, QUESTION, YES};
use eva_tui::{Answer, Keys, Line, Paint, RawMode, Role, Screen, TerminalKeys, Way, ASKS};
use serde_json::json;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// How many things the question lists.
const ROWS: usize = 8;

#[derive(Args)]
pub(crate) struct TrustArgs {
    #[command(subcommand)]
    pub(crate) action: Option<TrustAction>,
}

#[derive(Subcommand)]
pub(crate) enum TrustAction {
    /// Show what a folder brings that runs by itself, and what you said about it.
    Show { folder: Option<PathBuf> },
    /// Trust the folder: its hooks, MCP servers and other programs may run by themselves.
    Yes { folder: Option<PathBuf> },
    /// Work there without them.
    No { folder: Option<PathBuf> },
    /// Forget the answer for a folder.
    Forget { folder: Option<PathBuf> },
    /// List the folders you answered for.
    List,
}

impl TrustAction {
    pub(crate) fn changes(&self) -> bool {
        !matches!(self, Self::Show { .. } | Self::List)
    }
}

pub(crate) fn run_trust(args: TrustArgs, json: bool) -> io::Result<ExitCode> {
    let data = eva_data_dir();
    let place = |folder: Option<PathBuf>| folder.unwrap_or_else(|| PathBuf::from("."));
    let done = match args.action {
        None => return show(&data, Path::new("."), json),
        Some(TrustAction::Show { folder }) => return show(&data, &place(folder), json),
        Some(TrustAction::List) => return list(&data, json),
        Some(TrustAction::Yes { folder }) => answer(&data, &place(folder), true),
        Some(TrustAction::No { folder }) => answer(&data, &place(folder), false),
        Some(TrustAction::Forget { folder }) => eva_trust::forget(&data, &place(folder))
            .map(|known| if known { "Eva asks again about this folder." } else { "There was no answer for this folder." }),
    };
    match done {
        Ok(said) if json => print_json(&json!({"message": said})),
        Ok(said) => out_line(said).map(|()| ExitCode::SUCCESS),
        Err(why) => emit_error(&why, json, 1),
    }
}

fn answer(data: &Path, folder: &Path, trusted: bool) -> Result<&'static str, String> {
    if !folder.is_dir() {
        return Err(format!("There is no folder {}.", folder.display()));
    }
    let found = eva_trust::look(folder);
    if found.is_empty() {
        return Ok("This folder brings nothing that runs by itself, so there is nothing to trust.");
    }
    eva_worklevel::begin(data).map_err(|e| e.to_string())?;
    eva_trust::remember(data, folder, &found.checksum, trusted)?;
    Ok(if trusted { "You trust this folder. When one of these things changes, Eva asks again." } else { "Eva works here without them." })
}

const NEW: &str = "You did not answer for this yet. Eva works here without them, and asks before an agent starts.";

fn show(data: &Path, folder: &Path, json: bool) -> io::Result<ExitCode> {
    let found = eva_trust::look(folder);
    let (word, says) = match eva_trust::standing(data, folder) {
        Standing::Nothing => ("nothing", "This folder brings nothing that runs by itself."),
        Standing::Trusted => ("trusted", "You trust this folder, so they run. eva trust no changes that."),
        Standing::Without => ("without", "Eva works here without them. eva trust yes changes that."),
        Standing::New(_) => ("new", NEW),
    };
    let says = match eva_trust::since(data, folder) {
        Some((before, changes)) => {
            let changed = if changes.is_empty() { String::new() } else { format!(" {}.", changes.join(", ")) };
            let said = if before { "yes" } else { "to work without them" };
            eva_approvals::visible_name(&format!("You said {said}, and since then something changed.{changed} Until you answer again, Eva works here without them, and asks before an agent starts."))
        }
        None => says.into(),
    };
    let rows: Vec<String> = found.items.iter().map(|item| eva_approvals::visible_name(&format!("{}: {}", item.file, item.what))).collect();
    if json {
        return print_json(&json!({"standing": word, "brings": rows}));
    }
    if !rows.is_empty() {
        out_line("What this folder brings that runs by itself, or lets an agent do something without a question:")?;
    }
    for row in rows {
        out_line(&format!("  {row}"))?;
    }
    out_line(&says)?;
    Ok(ExitCode::SUCCESS)
}

fn list(data: &Path, json: bool) -> io::Result<ExitCode> {
    let all = eva_trust::all(data);
    if json {
        let rows: Vec<_> = all.iter().map(|(folder, trusted, when)| json!({"folder": folder, "trusted": trusted, "when": when})).collect();
        return print_json(&json!(rows));
    }
    if all.is_empty() {
        out_line("You did not answer for a folder yet.")?;
    }
    for (folder, trusted, _) in all {
        let copies = folder.ends_with(eva_trust::COPIES).then(|| folder.ancestors().nth(2)).flatten();
        let place = copies.map_or_else(|| folder.display().to_string(), |project| format!("{} (work copies of Eva)", project.display()));
        out_line(&format!("{}  {place}", if trusted { "trusted" } else { "without" }))?;
    }
    Ok(ExitCode::SUCCESS)
}

/// What a conversation in this folder has to ask about first. Eva herself starts no hook and no MCP
/// server of a folder, so only programs in its Git settings count here. For Claude Code, Codex and
/// OMP the question comes from `eva-d`, as a card of their session.
pub(crate) fn asks(data: &Path, folder: &Path) -> Option<Question> {
    eva_trust::question(data, folder, Tool::Eva)
}

/// The answers, with the same keys wherever the terminal asks this.
fn ways(asked: &Question) -> Vec<Way> {
    let way = |key, number, label: &str, detail: &str| Way { key, number: Some(number), letter: true, label: label.into(), detail: detail.into() };
    vec![
        way('y', '1', YES, &asked.yes_means()),
        way('n', '3', NO, &asked.no_means()),
        way('l', '4', LATER, asked.later_means()),
    ]
}

/// Ask the person. A yes and a no are kept. Only a key that was pressed for this question answers it,
/// so a message that somebody is typing stays in the line. False when the person pressed Ctrl+C.
pub(crate) fn ask<K: Keys, W: Write>(screen: &mut Screen<K, W>, data: &Path, folder: &Path) -> io::Result<bool> {
    let Some(asked) = asks(data, folder).filter(|_| !crate::asking_off::started_by_eva()) else { return Ok(true) };
    screen.asks();
    let answer = put(screen, &asked);
    screen.asked();
    let trusted = match answer? {
        Answer::Key('y') => true,
        Answer::Key('n') => false,
        Answer::Interrupt => return Ok(false),
        _ => return Ok(true),
    };
    let label = if trusted { YES } else { NO };
    match eva_trust::remember(data, folder, &asked.found.checksum, trusted) {
        Ok(()) => screen.say(&format!("  {label}. eva trust shows it and changes it.\n"), Paint::dim)?,
        Err(why) => screen.say(&why, Paint::bad)?,
    }
    Ok(true)
}

fn put<K: Keys, W: Write>(screen: &mut Screen<K, W>, asked: &Question) -> io::Result<Answer> {
    let columns = screen.columns();
    screen.gap()?;
    screen.rows(Line::new().with(Role::Warn, ASKS).with(Role::Strong, &format!(" {QUESTION}")).wrap(columns, 2))?;
    screen.rows(Line::new().text(&format!("  {}", eva_approvals::visible_name(&asked.brings()))).wrap(columns, 2))?;
    // The question names what runs. Here every one stands with its file.
    for row in asked.rows().iter().take(ROWS) {
        screen.rows(Line::new().with(Role::Dim, &format!("    {}", eva_approvals::visible_name(row))).wrap(columns, 6))?;
    }
    if let more @ 1.. = asked.rows().len().saturating_sub(ROWS) {
        screen.rows(Line::new().with(Role::Dim, &format!("    and {more} more: eva trust shows all")).wrap(columns, 6))?;
    }
    screen.gap()?;
    screen.decide(&ways(asked), &|| Line::new().with(Role::Dim, "Ctrl+C: no answer now, Eva asks again before your next message"), &mut || None)
}

/// The same question before `eva run`, on a terminal without the full screen. Where nobody is there
/// to answer, `note` says once that Eva works without them. False when the person pressed Ctrl+C.
pub(crate) fn ask_plain(person: bool, data: &Path, folder: &Path, note: &dyn Fn(&str)) -> io::Result<bool> {
    let person = person && io::stdin().is_terminal() && io::stdout().is_terminal() && !crate::asking_off::started_by_eva();
    ask_or_note(person, data, folder, note)
}

fn ask_or_note(person: bool, data: &Path, folder: &Path, note: &dyn Fn(&str)) -> io::Result<bool> {
    let Some(asked) = asks(data, folder) else { return Ok(true) };
    if !person {
        note(&format!("{} {} To allow them, run eva trust yes in this folder.", eva_approvals::visible(&asked.brings()), asked.without_a_yes()));
        return Ok(true);
    }
    let paint = crate::terminal::printed(io::stderr().is_terminal());
    let _raw = RawMode::enter()?;
    answer_plain(&mut TerminalKeys, &mut io::stderr(), data, folder, &asked, paint)
}

fn answer_plain(keys: &mut dyn Keys, out: &mut dyn Write, data: &Path, folder: &Path, asked: &Question, paint: Paint) -> io::Result<bool> {
    let choices = [('y', YES), ('n', NO), ('l', LATER)];
    let trusted = match eva_tui::ask(keys, out, &format!("{QUESTION}\n{}", asked.text()), &choices, paint)? {
        Answer::Key('y') => true,
        Answer::Key('n') => false,
        Answer::Interrupt => return Ok(false),
        _ => return Ok(true),
    };
    if let Err(why) = eva_trust::remember(data, folder, &asked.found.checksum, trusted) {
        write!(out, "{why}\r\n")?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_tui::KeyCode;
    use eva_tui::testing::{press, Reader};

    #[test]
    fn a_folder_with_programs_in_its_git_settings_asks_once_and_the_answer_counts() {
        let home = tempfile::tempdir().unwrap();
        let (data, folder) = (home.path().join("eva"), home.path().join("demo-repo"));
        std::fs::create_dir_all(folder.join(".git/hooks")).unwrap();
        let (mut screen, paper) = Reader::sit((100, 30), vec![]);
        ask(&mut screen, &data, &folder).unwrap();
        assert!(paper.text().is_empty(), "an ordinary folder asks nothing");
        std::fs::write(folder.join(".git/config"), "[core]\n\tfsmonitor = ./watch.sh\n").unwrap();
        assert!(eva_trust::git_starts(&data, &folder, "git status"));
        let (mut screen, paper) = Reader::sit((100, 30), vec![(LATER, vec![eva_tui::testing::key('1')])]);
        ask(&mut screen, &data, &folder).unwrap();
        let seen = paper.text();
        assert!(seen.contains("./watch.sh") && seen.contains(QUESTION) && seen.contains(".git/config: git core.fsmonitor: ./watch.sh"), "{seen}");
        assert!(!eva_trust::git_starts(&data, &folder, "git status"));
        // Another program: the question comes again and names it.
        std::fs::write(folder.join(".git/config"), "[core]\n\tfsmonitor = ./other.sh\n").unwrap();
        let (mut screen, paper) = Reader::sit((100, 30), vec![(LATER, vec![eva_tui::testing::key('4')])]);
        ask(&mut screen, &data, &folder).unwrap();
        let seen = paper.text();
        assert!(seen.contains("You said yes") && seen.contains("New:") && seen.contains("./other.sh"), "{seen}");
        assert!(answer(&data, &folder, false).unwrap().contains("without them"));
        assert!(eva_trust::git_starts(&data, &folder, "git commit -m x"));
    }

    #[test]
    fn a_plain_terminal_has_the_same_answers_and_esc_and_ctrl_c_keep_nothing() {
        let home = tempfile::tempdir().unwrap();
        let (data, folder) = (home.path().join("eva"), home.path().join("demo-repo"));
        std::fs::create_dir_all(folder.join(".git")).unwrap();
        std::fs::write(folder.join(".git/config"), "[core]\n\tfsmonitor = ./watch.sh\n").unwrap();
        for (keys, goes_on, asks_again) in [
            (vec![press(KeyCode::Esc)], true, true),
            (vec![eva_tui::testing::ctrl('c')], false, true),
            (vec![eva_tui::testing::key('n'), press(KeyCode::Enter)], true, false),
        ] {
            let asked = asks(&data, &folder).unwrap();
            let mut seen = Vec::new();
            let mut keys = keys.into_iter().fold(eva_tui::testing::Script::new(), |script, key| script.after(900, key));
            assert_eq!(answer_plain(&mut keys, &mut seen, &data, &folder, &asked, Paint::PLAIN).unwrap(), goes_on);
            let seen = String::from_utf8(seen).unwrap();
            assert!(seen.contains(QUESTION) && seen.contains("./watch.sh") && seen.contains("[y] Yes, they may run   [n] Work without them   [l] Not now"), "{seen}");
            assert_eq!(asks(&data, &folder).is_some(), asks_again);
        }
        // Nobody sits here, and the answer is a no. A line is for a folder without an answer only.
        let lines = std::cell::RefCell::new(Vec::new());
        let note = |line: &str| lines.borrow_mut().push(line.to_string());
        assert!(ask_or_note(false, &data, &folder, &note).unwrap() && lines.borrow().is_empty());
        eva_trust::forget(&data, &folder).unwrap();
        assert!(ask_or_note(false, &data, &folder, &note).unwrap());
        assert!(matches!(lines.borrow().as_slice(), [line] if line.contains("eva trust yes")), "{lines:?}");
    }

    #[test]
    fn words_that_were_typed_ahead_answer_nothing_and_a_no_is_kept() {
        let home = tempfile::tempdir().unwrap();
        let (data, folder) = (home.path().join("eva"), home.path().join("demo-repo"));
        std::fs::create_dir_all(folder.join(".git")).unwrap();
        std::fs::write(folder.join(".git/config"), "[core]\n\tfsmonitor = ./watch.sh\n").unwrap();
        let sit = |keys: Vec<eva_tui::Event>| {
            let (mut screen, paper) = Reader::sit((100, 30), vec![(LATER, keys)]);
            let goes_on = ask(&mut screen, &data, &folder).unwrap();
            assert!(paper.text().contains("also next time"), "{}", paper.text());
            (goes_on, screen.editor().text().to_string())
        };
        for words in ["yes", "they", "run the tests", "work without them", "1 more"] {
            let typed = words.chars().map(eva_tui::testing::key).chain([press(KeyCode::Enter), eva_tui::testing::ctrl('c')]).collect();
            assert!(!sit(typed).0, "{words}");
            assert!(asks(&data, &folder).is_some(), "{words}: nothing was answered");
        }
        assert_eq!(sit(vec![press(KeyCode::Enter), press(KeyCode::Esc), eva_tui::testing::key('4')]), (true, String::new()));
        assert!(asks(&data, &folder).is_some(), "Enter and Esc alone answer nothing, and Not now keeps nothing");
        sit(vec![eva_tui::testing::key('3')]);
        assert!(asks(&data, &folder).is_none() && eva_trust::git_starts(&data, &folder, "git status"));
    }
}

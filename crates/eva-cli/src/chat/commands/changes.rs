//! What Eva changed: /diff, /undo and /redo.

use super::eva::wait;
use eva_harness::Back;
use eva_tui::{Answer, Keys, Line, Paint, Role, Screen};
#[cfg(feature = "full")]
use serde_json::Value;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// Rows of a change that are shown here. The rest is for a page, an editor or Git.
const ROWS: usize = 400;

/// What an undo does, or would do.
#[derive(Default)]
pub(crate) struct Undone {
    pub(crate) files: Vec<Back>,
    /// How often Eva worked on that job. More than once when the check of `eva run --check` failed.
    pub(crate) rounds: usize,
    /// Commands of the same message. They stay done.
    pub(crate) commands: Vec<String>,
    /// Commands of a newer message that had no undoable file changes.
    pub(crate) later_commands: Vec<String>,
    /// Whole sentences about what a command changed and Eva did not keep.
    pub(crate) missed: Vec<String>,
}

impl Undone {
    #[cfg(feature = "full")]
    pub(crate) fn read(value: Value) -> Result<Self, String> {
        let broken = |_| "Eva's answer could not be read.".to_string();
        let missed = value
            .get("change")
            .and_then(|c| c.get("missed"))
            .or_else(|| value.get("missed"))
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        Ok(Self {
            files: serde_json::from_value(value["files"].clone()).map_err(broken)?,
            commands: serde_json::from_value(value["commands"].clone()).map_err(broken)?,
            later_commands: value.get("later_commands").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default(),
            missed,
            rounds: value["rounds"].as_u64().unwrap_or(1) as usize,
        })
    }
}

/// Show what would happen, ask, and do it. `run(look, also)` only looks when `look` is true.
pub(crate) fn undo<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    redo: bool,
    run: &(dyn Fn(bool, &[String]) -> Result<Undone, String> + Sync),
) -> io::Result<()> {
    let found = match run(true, &[]) {
        Ok(found) => found,
        Err(why) => return screen.say(&why, Paint::bad),
    };
    let later = !redo && !found.later_commands.is_empty();
    if found.files.is_empty() {
        for line in &found.missed {
            screen.say(line, Paint::dim)?;
        }
        if later {
            let head = if found.later_commands.len() == 1 { "A command ran whose changes stay" } else { "Commands ran whose changes stay" };
            screen.say(&format!("{head}: {}", found.later_commands.join(", ")), Paint::warn)?;
            return screen.say("There is no other change of Eva to take back here.", Paint::dim);
        }
        let nothing = if redo { "There is no undo to take back." } else { "There is no change of Eva to take back here." };
        return screen.say(nothing, Paint::dim);
    }
    if later {
        let head = if found.later_commands.len() == 1 { "A later command ran whose changes stay" } else { "Later commands ran whose changes stay" };
        screen.say(&format!("{head}: {}", found.later_commands.join(", ")), Paint::warn)?;
        screen.say("Earlier changes from before that:", Paint::dim)?;
    }
    let paint = screen.paint();
    let format_back = |file: &Back| {
        let what = match (file.new_file, file.deleted_by_command, redo) {
            (true, _, false) => "  goes away, it is new",
            (true, _, true) => "  comes back",
            (_, true, false) => "  comes back (a command deleted it)",
            (_, true, true) => "  goes away (a command deleted it)",
            _ if file.partly => "  only the newest part, somebody changed it in between",
            _ => "",
        };
        format!(
            "  {} {} {}{}",
            file.path,
            paint.ok(&format!("+{}", file.added)),
            paint.bad(&format!("-{}", file.removed)),
            paint.dim(what)
        )
    };
    let (unsure, rest): (Vec<&Back>, Vec<&Back>) = found.files.iter().partition(|file| file.unsure);
    let (goes, stays): (Vec<&Back>, Vec<&Back>) = rest.into_iter().partition(|file| file.stays.is_empty());
    let mut rows: Vec<String> = goes.iter().copied().map(format_back).collect();
    rows.extend(stays.iter().map(|file| paint.dim(&format!("  {} {}.", file.path, file.stays))));
    if !unsure.is_empty() {
        rows.extend(eva_tui::wrap(unsure_heading(unsure.len()), screen.columns()));
        rows.extend(unsure.iter().copied().map(format_back));
    }
    for line in &found.missed {
        rows.extend(eva_tui::wrap(line, screen.columns()));
    }
    if !found.commands.is_empty() {
        rows.extend(eva_tui::wrap(&format!("Commands that ran are not undone: {}", found.commands.join(", ")), screen.columns()));
    }
    if !redo && found.rounds > 1 {
        rows.push(paint.dim(&format!("Eva worked on this job in {} rounds, because its check failed. All of them go back together.", found.rounds)));
    }
    screen.lines(&rows)?;
    if goes.is_empty() && unsure.is_empty() {
        return screen.say("Nothing was changed.", Paint::dim);
    }
    let ask_count = goes.len() + unsure.len();
    let files = if ask_count == 1 { "1 file".to_string() } else { format!("{ask_count} files") };
    let question = if redo {
        format!("Put Eva's changes to {files} back?")
    } else if later {
        format!("Take Eva's earlier changes to {files} back?")
    } else {
        format!("Take Eva's changes to {files} back?")
    };
    let choices = undo_choices(goes.len(), unsure.len());
    let also: Vec<String> = match screen.choose(&question, &choices, || None)? {
        Answer::Key('y') if !goes.is_empty() => Vec::new(),
        Answer::Key('a') if !unsure.is_empty() => unsure.iter().map(|file| file.path.clone()).collect(),
        _ => return screen.say("Nothing was changed.", Paint::dim),
    };
    match run(false, &also) {
        Ok(done) => {
            let stayed: Vec<&Back> = done.files.iter().filter(|file| !file.stays.is_empty()).collect();
            let count = done.files.len() - stayed.len();
            // Between the question and the answer somebody can have written to a file.
            let expected = |path: &str| goes.iter().any(|f| f.path == path) || also.iter().any(|p| p == path);
            for file in stayed.iter().filter(|file| expected(&file.path)) {
                screen.say(&format!("{} {}.", file.path, file.stays), Paint::warn)?;
            }
            let count = if count == 1 { "1 file is".to_string() } else { format!("{count} files are") };
            let after = if redo { "as Eva left it" } else { "as before Eva's changes. /redo turns that around" };
            screen.say(&format!("{count} {after}."), Paint::dim)
        }
        Err(why) => screen.say(&why, Paint::bad),
    }
}

/// What stands over files that changed while a command ran.
pub(crate) fn unsure_heading(files: usize) -> &'static str {
    if files == 1 {
        "Changed while a command ran. Eva cannot tell whether you wrote it:"
    } else {
        "Changed while a command ran. Eva cannot tell whether you wrote them:"
    }
}

/// One press takes all back, and it is the person who says that they wrote nothing in there.
pub(crate) fn undo_choices(sure: usize, unsure: usize) -> Vec<(char, &'static str)> {
    let all = if unsure == 1 { "All, I did not write it" } else { "All, I wrote none of them" };
    match (sure, unsure) {
        (_, 0) => vec![('y', "Yes"), ('n', "No")],
        (0, _) => vec![('a', all), ('n', "No")],
        _ => vec![('a', all), ('y', "Only what Eva wrote"), ('n', "No")],
    }
}

/// Changes of a project since its last commit.
pub(crate) struct Diff {
    pub(crate) text: String,
    pub(crate) new: Vec<String>,
    pub(crate) cut: bool,
}

impl Diff {
    #[cfg(feature = "full")]
    pub(crate) fn read(value: &Value) -> Self {
        let new = value["new"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
        Self { text: value["diff"].as_str().unwrap_or_default().into(), new, cut: value["cut"] == true }
    }

    /// Ask Git about this folder, without changing anything.
    pub(crate) fn of(folder: &Path) -> Result<Self, String> {
        let git = |args: &[&str]| -> Result<String, String> {
            let mut command = Command::new("git");
            command.args(["-c", "core.fsmonitor=false", "-C"]).arg(folder).args(args);
            let command = command.env("GIT_OPTIONAL_LOCKS", "0").env("GIT_TERMINAL_PROMPT", "0").stdin(Stdio::null());
            let out = command.output().map_err(|_| "Git is not installed on this computer.".to_string())?;
            if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).into_owned()) } else { Err("Git could not read this project.".into()) }
        };
        git(&["rev-parse", "--is-inside-work-tree"]).map_err(|why| if why.starts_with("Git is not") { why } else { "This folder is not a Git project.".into() })?;
        let from = if git(&["rev-parse", "--verify", "HEAD"]).is_ok() { "HEAD" } else { "--cached" };
        let text = git(&["diff", "--no-ext-diff", "--no-textconv", "--no-color", from, "--", "."])?;
        let new = git(&["ls-files", "--others", "--exclude-standard", "--", "."])?.lines().map(String::from).collect();
        Ok(Self { text, new, cut: false })
    }
}

/// `/diff`, or `/diff NAME` for the files with this in their path.
pub(crate) fn diff<K: Keys, W: Write>(screen: &mut Screen<K, W>, wanted: &str, read: impl FnOnce() -> Result<Diff, String> + Send) -> io::Result<()> {
    let found = match wait(screen, "Reading the changes…", read)? {
        Some(Ok(found)) => found,
        Some(Err(why)) => return screen.say(&why, Paint::dim),
        None => return screen.say("The changes could not be read.", Paint::bad),
    };
    let rows = rows(&found, wanted.trim());
    if rows.is_empty() {
        let none = if wanted.trim().is_empty() { "Nothing changed since the last commit.".to_string() } else { format!("Nothing changed in {}.", wanted.trim()) };
        return screen.say(&none, Paint::dim);
    }
    let columns = screen.columns();
    let row = |row: &(char, String)| {
        let role = match row.0 {
            '+' => Role::Ok,
            '-' => Role::Bad,
            'f' => Role::Strong,
            '@' => Role::Dim,
            _ => Role::Text,
        };
        Line::new().with(role, &row.1).clip(columns)
    };
    let shown: Vec<Line> = rows.iter().take(ROWS).map(row).collect();
    screen.rows(shown)?;
    if rows.len() > ROWS || found.cut {
        let more = rows.len().saturating_sub(ROWS);
        let more = if found.cut { "More".to_string() } else { format!("{more} more rows") };
        screen.say(&format!("… {more}. /diff and a name shows one file."), Paint::dim)?;
    }
    Ok(())
}

fn rows(diff: &Diff, wanted: &str) -> Vec<(char, String)> {
    let mut rows = Vec::new();
    for part in diff.text.split("diff --git ").skip(1) {
        let name = part.lines().next().and_then(|line| line.rsplit_once(" b/")).map_or("", |(_, name)| name);
        if !name.contains(wanted) {
            continue;
        }
        let body = || part.lines().skip_while(|line| !line.starts_with("@@"));
        let count = |sign: char| body().filter(|line| line.starts_with(sign)).count();
        rows.push(('f', format!("{name}  +{} -{}", count('+'), count('-'))));
        rows.extend(body().map(|line| {
            let sign = line.chars().next().unwrap_or(' ');
            // The place in the file is enough.
            let line = if sign == '@' { line.split(" @@").next().unwrap_or(line).trim_start_matches("@@ ").to_string() } else { line.to_string() };
            (sign, line)
        }));
        if part.contains("\nBinary files ") {
            rows.push(('@', "not a text file".into()));
        }
    }
    let new: Vec<&String> = diff.new.iter().filter(|name| name.contains(wanted)).collect();
    if !new.is_empty() {
        rows.push(('f', "New files, not in Git yet".into()));
        rows.extend(new.into_iter().map(|name| ('+', format!("  {name}"))));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_tui::testing::{key, Reader};

    use std::sync::Mutex;

    #[test]
    fn an_undo_shows_the_files_first_and_only_a_yes_does_it() {
        for (answer, done) in [('n', vec![true]), ('y', vec![true, false])] {
            let looked = Mutex::new(Vec::new());
            let run = |look, _also: &[String]| {
                looked.lock().unwrap().push(look);
                let stays = Back { path: "src/b.rs".into(), stays: "changed since then, so it stays as it is".into(), ..Back::default() };
                Ok(Undone { files: vec![Back { path: "src/a.rs".into(), added: 3, removed: 1, ..Back::default() }, stays], commands: vec!["cargo test".into()], ..Undone::default() })
            };
            let (mut screen, paper) = Reader::sit((80, 24), vec![("[y] Yes", vec![key(answer)])]);
            undo(&mut screen, false, &run).unwrap();
            let seen = paper.text();
            assert!(seen.contains("src/a.rs +3 -1") && seen.contains("src/b.rs changed since then, so it stays as it is."), "{seen}");
            assert!(seen.contains("Commands that ran are not undone: cargo test") && seen.contains("Take Eva's changes to 1 file back?"), "{seen}");
            assert!(!seen.contains("All, I wrote none of them"), "choice offered only when unsure files exist: {seen}");
            assert_eq!(*looked.lock().unwrap(), done);
        }
    }

    #[test]
    fn an_undo_names_files_deleted_by_a_command() {
        let deleted = Back { path: "list.txt".into(), removed: 3, deleted_by_command: true, ..Back::default() };
        let large = Back { path: "big.bin".into(), stays: "cannot come back: a command deleted it, and it was too large to keep".into(), ..Back::default() };
        let run = |_look, _also: &[String]| Ok(Undone { files: vec![deleted.clone(), large.clone()], commands: vec!["rm list.txt big.bin".into()], ..Undone::default() });
        let (mut screen, paper) = Reader::sit((100, 24), vec![("[y] Yes", vec![key('n')])]);
        undo(&mut screen, false, &run).unwrap();
        let seen = paper.text();
        assert!(seen.contains("list.txt +0 -3  comes back (a command deleted it)"), "{seen}");
        assert!(seen.contains("big.bin cannot come back: a command deleted it, and it was too large to keep."), "{seen}");
        let (mut screen, paper) = Reader::sit((100, 24), vec![("[y] Yes", vec![key('n')])]);
        undo(&mut screen, true, &run).unwrap();
        let seen = paper.text();
        assert!(seen.contains("list.txt +0 -3  goes away (a command deleted it)"), "{seen}");
    }

    #[test]
    fn an_undo_shows_unsure_files_offers_undo_these_too_and_prints_missed() {
        let u1 = Back { path: "mine.txt".into(), added: 1, unsure: true, stays: "changed while a command ran, so it stays as it is".into(), ..Back::default() };
        let u2 = Back { path: "other.txt".into(), removed: 2, unsure: true, stays: "changed while a command ran, so it stays as it is".into(), ..Back::default() };
        let normal = Back { path: "app.rs".into(), added: 2, ..Back::default() };

        // Yes leaves unsure files; All, I wrote none of them passes both unsure paths.
        for (choice, want_also) in [('y', vec![]), ('a', vec!["mine.txt".to_string(), "other.txt".to_string()])] {
            let calls: Mutex<Vec<(bool, Vec<String>)>> = Mutex::new(Vec::new());
            let run = |look, also: &[String]| {
                calls.lock().unwrap().push((look, also.to_vec()));
                Ok(Undone {
                    files: vec![normal.clone(), u1.clone(), u2.clone()],
                    missed: vec!["Some generated files were not kept.".into()],
                    ..Undone::default()
                })
            };
            let (mut screen, paper) = Reader::sit((100, 24), vec![("All, I wrote none of them", vec![key(choice)])]);
            undo(&mut screen, false, &run).unwrap();
            let seen = paper.text();
            assert!(seen.contains("Changed while a command ran. Eva cannot tell whether you wrote them:"), "{seen}");
            assert!(seen.contains("mine.txt +1 -0") && seen.contains("other.txt +0 -2"), "{seen}");
            assert!(seen.contains("Some generated files were not kept."), "{seen}");
            assert!(seen.contains("[a] All, I wrote none of them"), "{seen}");
            let recorded = calls.lock().unwrap();
            assert_eq!(recorded.len(), 2);
            assert_eq!(recorded[1], (false, want_also));
        }

        // Only one unsure file: singular wording, only "All, I did not write it" / "No", choosing No changes nothing.
        let calls: Mutex<Vec<(bool, Vec<String>)>> = Mutex::new(Vec::new());
        let run = |look, also: &[String]| {
            calls.lock().unwrap().push((look, also.to_vec()));
            Ok(Undone { files: vec![u1.clone()], ..Undone::default() })
        };
        let (mut screen, paper) = Reader::sit((100, 24), vec![("All, I did not write it", vec![key('n')])]);
        undo(&mut screen, false, &run).unwrap();
        let seen = paper.text();
        assert!(seen.contains("Changed while a command ran. Eva cannot tell whether you wrote it:"), "{seen}");
        assert!(!seen.contains("[y]") && seen.contains("[a] All, I did not write it"), "{seen}");
        assert_eq!(calls.lock().unwrap().len(), 1, "without choosing All, I wrote none of them it stays");
    }

    #[test]
    fn an_undo_says_when_it_takes_several_rounds_back() {
        let files = vec![Back { path: "a.txt".into(), added: 1, ..Back::default() }];
        for (rounds, said) in [(1, false), (3, true)] {
            let run = |_: bool, _: &[String]| Ok(Undone { files: files.clone(), rounds, ..Undone::default() });
            let (mut screen, paper) = Reader::sit((100, 24), vec![("[y] Yes", vec![key('n')])]);
            undo(&mut screen, false, &run).unwrap();
            assert_eq!(paper.text().contains("in 3 rounds, because its check failed"), said, "{}", paper.text());
        }
    }

    #[test]
    fn a_diff_names_the_files_and_can_show_one() {
        let text = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1,2 @@ fn a\n-old\n+new\n+more\ndiff --git a/b.txt b/b.txt\n--- a/b.txt\n+++ b/b.txt\n@@ -1 +0,0 @@\n-x\n";
        let diff = Diff { text: text.into(), new: vec!["c.txt".into()], cut: false };
        let all = rows(&diff, "");
        assert_eq!(all[0].1, "src/a.rs  +2 -1");
        assert_eq!(all[1].1, "-1 +1,2");
        assert_eq!(all.last().unwrap().1, "  c.txt");
        assert_eq!(rows(&diff, "b.txt").len(), 3);
    }

    #[test]
    fn an_undo_says_when_a_newer_message_ran_commands_whose_changes_stay() {
        let older = |_: bool, _: &[String]| Ok(Undone {
            files: vec![Back { path: "a.txt".into(), added: 1, ..Back::default() }],
            later_commands: vec!["echo x > target/out.txt".into()],
            ..Undone::default()
        });
        let (mut screen, paper) = Reader::sit((100, 24), vec![("[y] Yes", vec![key('n')])]);
        undo(&mut screen, false, &older).unwrap();
        let seen = paper.text();
        assert!(seen.contains("A later command ran whose changes stay: echo x > target/out.txt"), "{seen}");
        assert!(seen.contains("Earlier changes from before that:") && seen.contains("Take Eva's earlier changes to 1 file back?"), "{seen}");

        let only_later = |_: bool, _: &[String]| Ok(Undone { later_commands: vec!["mkdir out".into()], ..Undone::default() });
        let (mut screen, paper) = Reader::sit((100, 24), vec![]);
        undo(&mut screen, false, &only_later).unwrap();
        let seen = paper.text();
        assert!(seen.contains("A command ran whose changes stay: mkdir out") && seen.contains("no other change"), "{seen}");
    }

    #[test]
    fn a_diff_marks_long_rows_when_they_are_cut() {
        let text = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,3 @@\n     let short = 1;\n+    let very_long_line_that_exceeds_the_width_of_this_terminal = 42;\n";
        let found = Diff { text: text.into(), new: Vec::new(), cut: false };
        let (mut screen, paper) = Reader::sit((40, 24), vec![]);
        diff(&mut screen, "", || Ok(found)).unwrap();
        let shown = eva_tui::testing::show(paper.text().as_bytes(), 40);
        assert!(shown.iter().any(|row| row == "     let short = 1;"), "{shown:?}");
        let cut = shown.iter().find(|row| row.starts_with("+    let very_long_line")).expect(&shown.join("\n"));
        assert!(cut.ends_with('…') && eva_tui::width(cut) <= 40, "{cut:?}");
    }
}

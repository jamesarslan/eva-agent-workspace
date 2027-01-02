//! Framed approval cards (`--screen question`, `allow`, `allowed`): capped command preview with
//! syntax highlighting via `eva_tui::highlight_code`, Ctrl+O expansion, plain one-line summaries,
//! and a single dim receipt row after the choice.

use super::turn::{say_error, Approval, Decision, Said};
use crate::asking_off::{Allowed, Everything};
use crate::base::NOT_SHOWN;
use crate::harness_cmd::ALLOW_ONCE;
use chrono::Local;
use eva_tui::panels::ChangeRow;
use eva_tui::{Answer, Choice, Decide, Keys, Line, Paint, Role, Screen, Way};
use std::io::{self, Write};
use std::path::Path;
use std::time::Instant;

/// Maximum wrapped command rows shown before folding with `… N more lines · y or Ctrl+O shows all first`.
pub(crate) const MAX_COMMAND_ROWS: usize = 8;
/// Maximum width of a framed card (`min(84, W)`).
const CARD_WIDTH: usize = 84;
/// So long before its end a question says that it ends.
const SOON: i64 = 30;

fn card_inner(columns: usize) -> usize {
    CARD_WIDTH.min(columns).saturating_sub(4).max(8)
}

pub(crate) fn is_command_approval(approval: &Approval) -> bool {
    if approval.change.is_some() || approval.no.is_some() {
        return false;
    }
    let lower = approval.title.to_ascii_lowercase();
    lower.contains("run ") || lower.contains("command")
}

fn plain_summary_text(approval: &Approval, project: &Path) -> Option<String> {
    if !is_command_approval(approval) || approval.detail.trim().is_empty() {
        return None;
    }
    let after = approval
        .detail
        .split_once("\nAll that follows is the command:\n")
        .map_or(approval.detail.as_str(), |(_, rest)| rest);
    let bare = after.rsplit_once("\nin the folder ").map_or(after, |(cmd, _)| cmd).trim();
    let root = if project.as_os_str().is_empty() { Path::new(".") } else { project };
    eva_approvals::plain_summary(bare, root)
}

/// Whether `why` only restates what the risk line `summary` already says.
fn repeats_summary(summary: &str, why: &str) -> bool {
    let why = why.trim();
    if why.is_empty() {
        return true;
    }
    if why.trim_end_matches('.').eq_ignore_ascii_case(summary.trim().trim_end_matches('.')) {
        return true;
    }
    use eva_approvals::reason;
    matches!(
        (summary, why),
        ("Writes outside this folder", reason::WRITE_OUTSIDE | reason::CHANGE_OUTSIDE)
            | ("Pushes commits to a remote repository", reason::PUSH)
            | ("Deletes files outside this folder", reason::DELETE_OUTSIDE)
            | ("Deletes a folder in this project", reason::DELETE_FOLDER)
            | ("Reads a file that may hold keys or passwords", reason::SECRETS)
            | ("Changes a file that may hold keys or passwords", reason::SECRETS_CHANGE)
            | ("Connects to another computer", reason::REMOTE)
            | ("Installs software or packages", reason::INSTALL)
    ) || (why == reason::READ_OUTSIDE && summary.contains("outside this folder"))
}

/// The header rows above the command or change: risk summary plus any judge reason that adds more.
fn header_rows(approval: &Approval, project: &Path, inner: usize) -> Vec<Line> {
    let summary = plain_summary_text(approval, project);
    let mut header = summary
        .as_deref()
        .map_or_else(Vec::new, |text| Line::from(text).wrap(inner, 0));
    let why_role = if header.is_empty() { Role::Text } else { Role::Dim };
    for line in eva_tui::visible(&approval.why).lines() {
        if summary.as_deref().is_some_and(|text| repeats_summary(text, line)) {
            continue;
        }
        header.extend(Line::new().with(why_role, line).wrap(inner, 0));
    }
    if approval.cut {
        header.extend(Line::new().with(Role::Warn, NOT_SHOWN).wrap(inner, 0));
    }
    header
}

/// Every line of a change, whole, with its number, starting at column 1.
pub(crate) fn change_lines(file: &str, changed: &[ChangeRow], columns: usize) -> Vec<Line> {
    let wide = changed.iter().map(|row| row.line).max().unwrap_or(0).to_string().len();
    let room = columns.saturating_sub(wide + 3).max(8);
    let mut rows: Vec<Line> = eva_tui::exact(file, columns).into_iter().map(|r| Line::from(r.as_str())).collect();
    for row in changed {
        let (role, sign) = match row.sign {
            '+' => (Role::Add, "+"),
            '-' => (Role::Del, "−"),
            _ => (Role::Text, " "),
        };
        for (n, piece) in eva_tui::exact(&row.text, room).iter().enumerate() {
            let number = if n == 0 { row.line.to_string() } else { String::new() };
            rows.push(
                Line::new()
                    .with(Role::Dim, &format!("{number:>wide$} "))
                    .with(role, &format!("{} {piece}", if n == 0 { sign } else { " " })),
            );
        }
    }
    rows
}

/// Renders a command or detail starting at column 1, colouring inline code inside `python3 -c`,
/// `node -e`, `bash -c` with [`eva_tui::highlight_code`].
pub(crate) fn command_rows(detail: &str, is_command: bool, inner: usize) -> Vec<Line> {
    let Some((lang, prefix, code, suffix)) = is_command.then(|| split_inline_code(detail)).flatten() else {
        return eva_tui::exact(detail, inner).into_iter().map(|r| Line::from(r.as_str())).collect();
    };
    let vis_code = eva_tui::visible(code);
    if !detail.contains('\n') && eva_tui::exact(detail, inner).len() == 1 {
        let p = eva_tui::visible(prefix);
        let s = eva_tui::visible(suffix);
        let code_line = eva_tui::highlight_code(lang, &vis_code).into_iter().next().unwrap_or_default();
        return vec![Line::new().text(&p).and(code_line).text(&s)];
    }
    let mut rows = Vec::new();
    for row in eva_tui::exact(prefix.trim_end_matches('\n'), inner) {
        rows.push(Line::from(row.as_str()));
    }
    let body = vis_code.strip_prefix('\n').unwrap_or(&vis_code);
    let body = body.strip_suffix('\n').unwrap_or(body);
    for line in eva_tui::highlight_code(lang, body) {
        rows.extend(line.wrap_exact(inner));
    }
    let tail = suffix.trim_start_matches('\n');
    if !tail.is_empty() {
        for row in eva_tui::exact(tail, inner) {
            rows.push(Line::from(row.as_str()));
        }
    }
    rows
}

fn split_inline_code(detail: &str) -> Option<(&'static str, &str, &str, &str)> {
    const PREFIXES: &[(&str, &str, &[&str])] = &[
        ("python3", "python", &["-c"]),
        ("python", "python", &["-c"]),
        ("node", "js", &["-e", "--eval"]),
        ("bash", "sh", &["-c", "-lc"]),
        ("sh", "sh", &["-c"]),
    ];
    let rest = detail.trim_start();
    let prog_end = rest.find(char::is_whitespace)?;
    let prog = rest[..prog_end].rsplit('/').next().unwrap_or(&rest[..prog_end]);
    let (_, lang, flags) = PREFIXES.iter().find(|(name, _, _)| *name == prog)?;
    let rest = rest[prog_end..].trim_start_matches([' ', '\t']);
    let flag_end = rest.find(char::is_whitespace)?;
    if !flags.contains(&&rest[..flag_end]) {
        return None;
    }
    let rest = rest[flag_end..].trim_start_matches([' ', '\t']);
    let quote = rest.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    let code_start = detail.len() - rest.len() + 1;
    let bytes = detail.as_bytes();
    let mut i = code_start;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if quote == '"' && c == '\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if c == quote {
            let code = &detail[code_start..i];
            return (!code.trim().is_empty()).then_some((lang, &detail[..code_start], code, &detail[i..]));
        }
        i += 1;
    }
    None
}

pub(crate) fn ellipsis_row(more: usize, words_mode: bool) -> Line {
    let unit = if more == 1 { "line" } else { "lines" };
    let how = if words_mode { "type o to show all" } else { "y or Ctrl+O shows all first" };
    Line::new().with(Role::Dim, &format!("… {more} more {unit} · {how}"))
}

/// The framed "Allow everything?" confirmation card (`--screen allow`). Clears after choice.
pub(crate) fn confirmed<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    all: &mut Everything,
    gone: &mut dyn FnMut() -> Option<String>,
) -> io::Result<bool> {
    let owned = all.card_rows();
    let rows: Vec<&str> = owned.iter().filter(|s| !s.is_empty()).map(String::as_str).collect();
    let mut boxes = all.card_boxes();
    let ok = screen.confirm_card("Allow everything?", &rows, &mut boxes, gone)?;
    all.boxes[0].1 = boxes[0].1;
    all.boxes[1].1 = boxes[1].1;
    Ok(ok)
}

fn ways_for(approval: &Approval, here: &str, takes_text: bool) -> Vec<Way> {
    let way = |key: char, number: Option<char>, label: String| Way {
        key,
        number,
        letter: true,
        label,
        detail: String::new(),
    };
    let mut ways = Vec::new();
    if !approval.cut {
        ways.push(way(
            'y',
            Some('1'),
            if approval.yes == ALLOW_ONCE { "Allow once".into() } else { eva_approvals::visible_name(&approval.yes) },
        ));
    }
    if let Some(no) = &approval.no {
        ways.push(way('n', Some('3'), eva_approvals::visible_name(no)));
        ways.push(way('l', Some('4'), eva_trust::LATER.into()));
        return ways;
    }
    ways.push(way('n', Some('3'), "No".into()));
    if !approval.cut {
        if let Some(what) = &approval.always {
            ways.push(way('a', Some('2'), format!("Always this {here}: {}", eva_approvals::visible_name(what))));
        }
        if approval.tool {
            ways.push(way('t', None, "Always this tool".into()));
        }
        if approval.everything.is_some() {
            ways.push(way('e', None, "Everything…".into()));
        }
    }
    if takes_text {
        ways.push(Way { letter: false, ..way('i', Some('4'), "Tell Eva".into()) });
    }
    ways
}

/// Show one framed approval card (`--screen question`), handle Ctrl+O expansion and the second
/// confirmation card (`--screen allow`), and leave one dim receipt row (`--screen allowed`).
pub(super) fn put_question<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    mut approval: Approval,
    project: &Path,
    goes_on: bool,
    allowed: &mut Allowed,
    spot: Option<&super::commands::shared::Spot>,
) -> io::Result<Said> {
    use super::commands::shared::{self, Asks};
    use eva_approvals::{Mode, Verdict};
    let local = approval.local.take();
    let pending = local.as_ref().and_then(|(asking, step)| {
        let spot = spot?;
        match &spot.asks {
            Asks::Local(session) if std::sync::Arc::ptr_eq(session, asking) && !goes_on => Some((asking, step, spot)),
            _ => None,
        }
    });
    // Hosted cards stay under the daemon's control. Only the terminal's own
    // Native conversation may change mode here, never a vendor's question.
    let mode_at = pending.map(|(_, _, spot)| spot);
    #[cfg(feature = "full")]
    let mode_at = mode_at.or_else(|| {
        use super::commands::eva::Of;
        use shared::Modes;
        let spot = spot?;
        if local.is_some() || !matches!(spot.asks, Asks::Eva(_)) {
            return None;
        }
        matches!((&spot.of, &spot.modes),
            (Of::Chat { .. }, Modes::Sent(..)) | (Of::Work { native: true, .. }, Modes::Session)
        ).then_some(spot)
    });
    let columns = screen.columns();
    let inner = card_inner(columns);
    let title = eva_approvals::visible_name(&approval.title);
    let header = header_rows(&approval, project, inner);

    let detail_rows = match &approval.change {
        Some(change) => change_lines(&eva_approvals::visible_name(&change.file), &change.rows, inner),
        None if !approval.detail.trim().is_empty() => command_rows(&approval.detail, is_command_approval(&approval), inner),
        None => Vec::new(),
    };
    let is_cmd = is_command_approval(&approval);
    let mut expanded = false;

    let until = approval.until;
    let foot = move || {
        let end = if goes_on { "Ctrl+C leaves, it stays open" } else { "Ctrl+C stops the work" };
        let left = until.map(|until| (until - Local::now()).num_seconds());
        match (until, left) {
            (_, Some(left)) if left <= SOON => {
                Line::new().with(Role::Warn, &format!("Less than {SOON} seconds left")).with(Role::Dim, &format!(" · {end}"))
            }
            (Some(until), _) => Line::new().with(Role::Dim, &format!("Waits until {} · {end}", until.format("%H:%M"))),
            (None, _) if goes_on => Line::new().with(Role::Dim, &format!("Waits for your answer · {end}")),
            (None, _) if pending.is_some() => Line::new().with(Role::Dim, "Type /mode to change permissions · /yolo for full access"),
            (None, _) => Line::new(),
        }
    };
    let here = if goes_on { "session" } else if screen.takes_text() { "chat" } else { "run" };

    let (decision, receipt, said) = loop {
        // The worker can reach the next tool while the mode picker is still open.
        // Recheck the real step, never a title, a receipt or the status line.
        if let Some((asking, step, _)) = pending {
            let mode = asking.mode();
            if mode != Mode::Strict && !asking.plans() && eva_approvals::decide(mode, step) == Verdict::Run {
                if let Some(why) = (approval.gone)() {
                    screen.say(&why, Paint::dim)?;
                    return Ok(Said::Other);
                }
                asking.note(approval.detail.clone());
                *allowed = asking.now();
                break (Decision::Once, String::new(), Said::Yes(Instant::now()));
            }
        }
        let ways = ways_for(&approval, here, screen.takes_text());
        let label = |key: char| ways.iter().find(|w| w.key == key).map(|w| w.label.clone()).unwrap_or_default();
        let capped = is_cmd && !expanded && detail_rows.len() > MAX_COMMAND_ROWS;
        let mut body = header.clone();
        if !detail_rows.is_empty() {
            if !body.is_empty() {
                body.push(Line::new());
            }
            if capped {
                body.extend(detail_rows[..MAX_COMMAND_ROWS].iter().cloned());
                body.push(ellipsis_row(detail_rows.len() - MAX_COMMAND_ROWS, screen.words()));
            } else {
                body.extend(detail_rows.iter().cloned());
            }
        }
        match screen.decide_card_with_mode(&title, &body, &ways, &foot, &mut approval.gone, capped, mode_at.is_some())? {
            // A Work mode change can answer the pending step. Apply the same
            // visibility rule as a direct yes, but always let /ask revoke grants.
            Decide::Mode(command) if goes_on && command != "/ask" && approval.cut => {
                screen.say(NOT_SHOWN, Paint::warn)?;
            }
            Decide::Mode(command) if goes_on && command != "/ask" && capped => expanded = true,
            Decide::Mode(command) => {
                if let Some(spot) = mode_at {
                    super::show_own(screen, &command)?;
                    match command.as_str() {
                        "/ask" => shared::ask_again(screen, spot)?,
                        "/yolo" => shared::mode(screen, spot, "full")?,
                        _ => shared::mode(screen, spot, command.trim_start_matches("/mode").trim())?,
                    }
                    if let Some(now) = super::working::allowed_here(spot) {
                        if now != *allowed || command == "/ask" {
                            approval.always = None;
                        }
                        *allowed = now;
                    }
                    // Only the daemon can answer a hosted question under the new mode.
                    if let Some(why) = (approval.gone)() {
                        screen.say(&why, Paint::dim)?;
                        return Ok(Said::Other);
                    }
                }
            }
            Decide::Expand => expanded = true,
            // Nobody allows what they have not seen: a yes to a folded command opens it first.
            Decide::Answer(Answer::Key('y' | 'a' | 't' | 'e')) if capped => expanded = true,
            Decide::Answer(Answer::Key('y')) => {
                let words = if approval.yes == ALLOW_ONCE { "Allowed once".into() } else { label('y') };
                break (Decision::Once, words, Said::Yes(Instant::now()));
            }
            Decide::Answer(Answer::Key('a')) => {
                let what = approval.always.as_deref().map(eva_approvals::visible_name).unwrap_or_default();
                break (Decision::Always, format!("Always in this {here}: {what}"), Said::Yes(Instant::now()));
            }
            Decide::Answer(Answer::Key('t')) => break (Decision::Tool, label('t'), Said::Yes(Instant::now())),
            Decide::Answer(Answer::Key('i')) => match screen.ask_line("What should Eva do instead? Esc goes back.", false)? {
                Choice::Made(text) if !text.is_empty() => break (Decision::Instead(text.clone()), String::new(), Said::Instead(text)),
                Choice::Made(_) | Choice::Back | Choice::Interrupt => {}
            },
            Decide::Answer(Answer::Key('e')) => {
                let Some(all) = approval.everything.as_mut() else { continue };
                if !confirmed(screen, all, &mut approval.gone)? {
                    continue;
                }
                match (all.start)([all.boxes[0].1, all.boxes[1].1]) {
                    Ok(now) => {
                        *allowed = now;
                        screen.say("Allowed this session · /ask restores questions", Paint::dim)?;
                        return Ok(Said::Yes(Instant::now()));
                    }
                    Err(e) => {
                        say_error(screen, &e)?;
                        approval.everything = None;
                    }
                }
            }
            Decide::Answer(Answer::Key('l')) => break (Decision::Later, format!("{}. Nothing was kept", label('l')), Said::Other),
            Decide::Answer(Answer::Key(key)) => {
                let words = if approval.no.is_some() { label(key) } else { String::new() };
                break (Decision::No, words, Said::Other);
            }
            Decide::Answer(Answer::Interrupt) if goes_on => {
                screen.say("Not decided. It waits for your answer.", Paint::dim)?;
                return Ok(Said::Stop);
            }
            Decide::Answer(Answer::Interrupt) if approval.no.is_some() => {
                break (Decision::Later, "Nothing was kept. Stopping".into(), Said::Stop)
            }
            Decide::Answer(Answer::Interrupt) => break (Decision::No, "Not allowed. Stopping".into(), Said::Stop),
            Decide::Answer(Answer::Gone(why_gone)) => {
                for row in why_gone.lines() {
                    screen.rows(Line::new().with(Role::Dim, row).wrap(columns, 0))?;
                }
                return Ok(Said::Other);
            }
        }
    };
    match (approval.reply)(decision) {
        Ok(()) => if !receipt.is_empty() {
            screen.rows(Line::new().with(Role::Dim, &receipt).wrap(columns, 0))?;
        },
        Err(e) => {
            say_error(screen, &e)?;
            return Ok(match said {
                Said::Yes(_) => Said::Other,
                Said::Instead(text) => Said::Send(text),
                said => said,
            });
        }
    }
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_tui::testing::{key, press, Reader};
    use eva_tui::{Editor, KeyCode, Paint};
    use std::sync::{Arc, Mutex};

    fn fake_approval(detail: &str, everything: Option<Everything>) -> Approval {
        Approval {
            title: "Run this command?".into(),
            detail: detail.into(),
            change: None,
            cut: false,
            why: "This needs your approval.".into(),
            yes: ALLOW_ONCE.into(),
            no: None,
            always: None,
            tool: false,
            everything,
            until: None,
            reply: Box::new(|_| Ok(())),
            local: None,
            gone: Box::new(|| None),
        }
    }

    #[test]
    fn inline_code_uses_markdown_highlighter_roles() {
        let py = command_rows("python3 -c '\nfrom pathlib import Path\n# note\nprint(\"hi\", 7)\n'", true, 80);
        let roles: Vec<Role> = py.iter().flat_map(|l| l.spans().iter().map(|s| s.role)).collect();
        assert!(roles.contains(&Role::Keyword) && roles.contains(&Role::Ok) && roles.contains(&Role::Number) && roles.contains(&Role::Dim), "{py:?}");
        let js = command_rows("node -e 'const x = 1; console.log(\"hi\")'", true, 80);
        assert!(js.iter().flat_map(|l| l.spans()).any(|s| s.role == Role::Keyword), "{js:?}");
        let sh = command_rows("bash -c 'if true; then echo hi; fi'", true, 80);
        assert!(sh.iter().flat_map(|l| l.spans()).any(|s| s.role == Role::Keyword), "{sh:?}");
        let plain = command_rows("git push origin main", true, 80);
        assert!(plain.iter().all(|l| l.spans().iter().all(|s| s.role == Role::Text)));
    }

    #[test]
    fn a_yes_to_a_folded_command_opens_it_first_and_allows_nothing() {
        let cmd = (1..=22).map(|n| format!("echo row_{n}")).collect::<Vec<_>>().join("\n");
        let (mut screen, paper) = Reader::sit(
            (80, 24),
            vec![
                ("14 more lines · y or Ctrl+O shows all first", vec![key('y'), press(KeyCode::Enter)]),
                ("echo row_22", vec![key('3')]),
            ],
        );
        let mut allowed = Allowed::default();
        let said = put_question(&mut screen, fake_approval(&cmd, None), Path::new("/srv/demo"), false, &mut allowed, None).unwrap();
        screen.close().unwrap();
        assert!(matches!(said, Said::Other));
        let bytes = paper.text();
        let (before, after) = bytes.split_once("14 more lines · y or Ctrl+O shows all first").unwrap();
        assert!(before.contains("┌─ ? Run this command?") && before.contains("echo row_1") && before.contains("echo row_8"));
        assert!(!before.contains("echo row_9"));
        assert!(after.contains("echo row_9") && after.contains("echo row_22") && !after.contains("Not allowed"));
    }

    #[test]
    fn repeating_judge_reason_is_omitted_while_extra_reason_stays() {
        let project = Path::new("/srv/demo");
        let mut outside = fake_approval("cat > /tmp/notes.txt <<'EOF'\nhello\nEOF", None);
        outside.why = eva_approvals::reason::WRITE_OUTSIDE.into();
        let rows: Vec<String> = header_rows(&outside, project, 76).iter().map(Line::plain).collect();
        assert_eq!(rows, ["Writes outside this folder"]);

        let mut extra = fake_approval("cat > /tmp/notes.txt <<'EOF'\nhello\nEOF", None);
        extra.why = eva_approvals::reason::JUDGE_STOPS.into();
        let rows: Vec<String> = header_rows(&extra, project, 76).iter().map(Line::plain).collect();
        assert_eq!(rows[0], "Writes outside this folder");
        assert!(rows[1..].join(" ").contains("second model"), "{rows:?}");

        let mut publish = fake_approval("cargo publish", None);
        publish.why = eva_approvals::reason::PUBLISH.into();
        let rows: Vec<String> = header_rows(&publish, project, 76).iter().map(Line::plain).collect();
        assert_eq!(rows, ["Publishes a package", "Publishing a package cannot be undone."]);
    }

    #[test]
    fn allow_everything_card_matches_design_sheet_and_leaves_one_dim_receipt() {
        let started = Arc::new(Mutex::new(None));
        let kept = Arc::clone(&started);
        let offer = Everything {
            warning: crate::asking_off::warning_text(eva_approvals::WARNING, eva_approvals::NEVER),
            boxes: [
                (eva_approvals::BOX_IN_MY_NAME.into(), true),
                (eva_approvals::BOX_DELETES.into(), true),
            ],
            start: Box::new(move |boxes| {
                *kept.lock().unwrap() = Some(boxes);
                Ok(Allowed { words: "Allow everything".into(), all: true })
            }),
        };
        let (mut screen, paper) = Reader::sit(
            (120, 30),
            vec![
                ("e Everything…", vec![key('e'), press(KeyCode::Enter)]),
                ("n Keep asking", vec![key('y')]),
            ],
        );
        let mut allowed = Allowed::default();
        let said = put_question(&mut screen, fake_approval("cat /etc/hosts", Some(offer)), Path::new("/srv/demo"), false, &mut allowed, None).unwrap();
        screen.close().unwrap();
        assert!(matches!(said, Said::Yes(_)));
        assert_eq!(*started.lock().unwrap(), Some([true, true]));
        let bytes = paper.text();
        let mut term = eva_tui::testing::Term::new(120, 30);
        term.feed(bytes.as_bytes());
        let final_rows = term.all().iter().map(|r| r.trim_end()).collect::<Vec<_>>().join("\n");
        assert!(bytes.contains("┌─ ? Allow everything?"), "{bytes}");
        assert!(bytes.contains("Eva can run commands, edit files and browse without asking."), "{bytes}");
        assert!(bytes.contains("Eva never wipes disks or home folders or alters safety, approvals or keys."), "{bytes}");
        assert!(bytes.contains("Ask before paying, sending or publishing in my name"), "{bytes}");
        assert!(bytes.contains("Ask before deleting outside the project or rewriting shared history"), "{bytes}");
        assert!(bytes.contains("Reads one file outside this folder"), "{bytes}");
        assert!(!final_rows.contains("Eva never wipes disks"), "card clears after choice: {final_rows}");
        assert!(final_rows.contains("Allowed this session · /ask restores questions"), "{final_rows}");
    }

    #[test]
    fn everything_starts_at_column_one_and_widest_is_120() {
        for (w, expected) in [(80usize, 79), (200, 120)] {
            let s = Screen::new(eva_tui::testing::Script::new().sized(w, 24), Vec::new(), Paint::PLAIN, Editor::default());
            assert_eq!(s.columns(), expected);
            let mut md = eva_tui::Markdown::new(s.columns(), Paint::PLAIN);
            let answer = md.push("Here is the answer.") + &md.finish();
            assert!(answer.starts_with("Here is the answer."));
        }
    }
}

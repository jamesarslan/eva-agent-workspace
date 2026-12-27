//! The "/" menu: which commands fit what was typed, recency + usefulness ordering, live state,
//! and right-edge scroll indicator.

use super::Command;
use crate::keymap::{hint_text, Hint};
use crate::line::Line;
use crate::message::Mention;
use crate::signs::{BETWEEN, MARK, SCROLL_THUMB, SCROLL_TRACK};
use crate::text::{clip, clip_start, pad, width};
use crate::theme::Role;
use std::cmp::Reverse;

/// Maximum layout width for the menu and its right-edge scroll track (`W = min(120, columns - 1)`).
const MAX_WIDTH: usize = 120;
/// Width of the command name column; longer names push on.
const NAME_WIDTH: usize = 16;

/// How well a command fits a word. Smaller is better.
fn rank(command: &Command, word: &str) -> Option<u8> {
    if word.is_empty() {
        return Some(0);
    }
    let name = command.name.to_lowercase();
    let also = || command.also.iter().map(|name| name.to_lowercase());
    let begins = |text: &str| text.split(|c: char| !c.is_alphanumeric()).any(|part| part.starts_with(word));
    Some(match () {
        () if name == word => 0,
        () if also().any(|other| other == word) => 1,
        () if name.starts_with(word) => 2,
        () if name.contains(word) => 3,
        () if also().any(|other| other.starts_with(word)) => 4,
        () if word.len() > 1 && also().any(|other| begins(&other)) => 5,
        () if word.len() > 2 && begins(&command.help.to_lowercase()) => 6,
        () => return None,
    })
}

/// The commands that fit `word`, with the other name by which one was found.
/// When only "/" is typed (`word` is empty), recently used commands stand first, then the most
/// useful ones, then the rest in list order.
pub(super) fn fitting<'a>(commands: &'a [Command], recent: &[String], word: &str) -> Vec<(&'a Command, Option<&'a str>)> {
    let word = word.to_lowercase();
    let shown = commands.iter().filter(|command| !command.help.is_empty());
    if word.is_empty() {
        let mut found: Vec<(Option<usize>, Reverse<u8>, &Command)> = shown
            .map(|command| {
                let recency = recent.iter().position(|name| name.eq_ignore_ascii_case(&command.name));
                (recency, Reverse(command.often), command)
            })
            .collect();
        // Recently used first (by recency index), then most useful (`often` desc), then list order.
        found.sort_by_key(|(recency, often, _)| (recency.is_none(), recency.unwrap_or(usize::MAX), *often));
        return found.into_iter().map(|(_, _, command)| (command, None)).collect();
    }
    let mut found: Vec<(u8, &Command)> = shown.filter_map(|command| Some((rank(command, &word)?, command))).collect();
    // What fits equally well keeps the order of the list.
    found.sort_by_key(|(rank, _)| *rank);
    let by = |rank: u8, command: &'a Command| {
        let other = || command.also.iter().copied().find(|name| name.to_lowercase().contains(&word));
        matches!(rank, 1 | 4 | 5).then(other).flatten()
    };
    found.into_iter().map(|(rank, command)| (command, by(rank, command))).collect()
}

/// Render the "/" command menu or "@" mention menu: live state in normal colour, dim help,
/// bold accent focus mark and name, right-edge scroll mark, and position/keys footer on overflow.
pub(super) fn view(
    matches: &[(&Command, Option<&str>)],
    offers: &[Mention],
    is_mention: bool,
    selected: usize,
    columns: usize,
    max_rows: usize,
) -> Vec<Line> {
    if !matches.is_empty() {
        return render_commands(matches, selected, columns, max_rows);
    }
    if is_mention && !offers.is_empty() {
        return render_mentions(offers, selected, columns, max_rows);
    }
    Vec::new()
}

fn command_label(c: &Command) -> String {
    if c.mark.is_empty() { format!("/{}", c.name) } else { format!("/{} {}", c.name, c.mark) }
}

fn scroll_thumb(total: usize, first: usize, max_rows: usize) -> (usize, usize) {
    let thumb_len = ((max_rows * max_rows) / total).clamp(1, max_rows);
    let max_first = total.saturating_sub(max_rows).max(1);
    let thumb_start = if first == 0 {
        0
    } else if first >= max_first {
        max_rows - thumb_len
    } else {
        ((first * (max_rows - thumb_len) + max_first / 2) / max_first).min(max_rows - thumb_len)
    };
    (thumb_start, thumb_start + thumb_len)
}

fn add_scroll_mark(row: Line, w: usize, vis: usize, thumb: (usize, usize)) -> Line {
    let gap = w.saturating_sub(1).saturating_sub(row.width());
    let in_thumb = vis >= thumb.0 && vis < thumb.1;
    row.text(&" ".repeat(gap))
        .with(if in_thumb { Role::Accent } else { Role::Faint }, if in_thumb { SCROLL_THUMB } else { SCROLL_TRACK })
}

fn footer_row(selected: usize, total: usize, columns: usize) -> Line {
    let room = columns.saturating_sub(1).min(MAX_WIDTH);
    let count = format!("{} of {}", selected + 1, total);
    let full = format!("{count} {BETWEEN} {}", hint_text(Hint::Menu));
    let text = if width(&full) <= room { full } else { clip(&count, room) };
    Line::new().with(Role::Dim, &text)
}

fn render_commands(
    matches: &[(&Command, Option<&str>)],
    selected: usize,
    columns: usize,
    max_rows: usize,
) -> Vec<Line> {
    let total = matches.len();
    let w = columns.saturating_sub(1).min(MAX_WIDTH);
    let scrollable = total > max_rows && w >= 20;
    let room = if scrollable { w.saturating_sub(2) } else { w };
    let labels: Vec<String> = matches.iter().map(|(c, _)| command_label(c)).collect();
    let first = (selected + 1).saturating_sub(max_rows).min(total.saturating_sub(max_rows));
    let thumb = scroll_thumb(total, first, max_rows);

    let mut rows: Vec<Line> = matches
        .iter()
        .enumerate()
        .skip(first)
        .take(max_rows)
        .enumerate()
        .map(|(vis, (i, (c, by)))| {
            let chosen = i == selected;
            let name_max = room.saturating_sub(2);
            let name = if width(&labels[i]) > name_max { clip(&labels[i], name_max) } else { labels[i].clone() };
            let name_w = width(&name);
            let mut line = if chosen {
                Line::new().bold(Role::Accent, &format!("{MARK} ")).bold(Role::Accent, &name)
            } else {
                Line::new().text("  ").text(&name)
            };
            let pad_w = if name_w < NAME_WIDTH {
                (NAME_WIDTH - name_w).min(room.saturating_sub(2 + name_w))
            } else {
                usize::from(room > 2 + name_w)
            };
            if pad_w > 0 {
                line = line.text(&" ".repeat(pad_w));
            }

            let left = room.saturating_sub(line.width());
            if left > 0 {
                if let Some(state) = c.state.as_deref().filter(|s| !s.is_empty()) {
                    line = line.text(&clip(state, left));
                    if let Some(alias) = by {
                        let rest = room.saturating_sub(line.width());
                        let note = format!(" (also: {alias})");
                        if rest >= width(&note) {
                            line = line.with(Role::Dim, &note);
                        }
                    }
                } else {
                    let help = by.map_or_else(|| c.help.to_string(), |alias| format!("{} (also: {alias})", c.help));
                    line = line.with(Role::Dim, &clip(&help, left));
                }
            }
            if scrollable { add_scroll_mark(line, w, vis, thumb) } else { line }
        })
        .collect();

    if total > max_rows {
        rows.push(footer_row(selected, total, columns));
    }
    rows
}

fn render_mentions(offers: &[Mention], selected: usize, columns: usize, max_rows: usize) -> Vec<Line> {
    let total = offers.len();
    let w = columns.saturating_sub(1).min(MAX_WIDTH);
    let scrollable = total > max_rows && w >= 20;
    let room = if scrollable { w.saturating_sub(2) } else { w };
    let items: Vec<(String, &str)> = offers
        .iter()
        .map(|row| (clip_start(&row.name, columns.saturating_sub(6)) + if row.folder { "/" } else { "" }, row.about.as_str()))
        .collect();
    let longest = items.iter().map(|(name, _)| width(name)).max().unwrap_or(0).min(room * 2 / 3) + 3;
    let first = (selected + 1).saturating_sub(max_rows).min(total.saturating_sub(max_rows));
    let thumb = scroll_thumb(total, first, max_rows);

    let mut rows: Vec<Line> = items
        .iter()
        .enumerate()
        .skip(first)
        .take(max_rows)
        .enumerate()
        .map(|(vis, (i, (name, about)))| {
            let chosen = i == selected;
            let name_col = pad(name, longest);
            let mut line = if chosen {
                Line::new().bold(Role::Accent, &format!("{MARK} ")).bold(Role::Accent, &name_col)
            } else {
                Line::new().text("  ").text(&name_col)
            };
            let help = clip(about, room.saturating_sub(line.width()));
            line = line.with(Role::Dim, &help);
            if scrollable { add_scroll_mark(line, w, vis, thumb) } else { line }
        })
        .collect();

    if total > max_rows {
        rows.push(footer_row(selected, total, columns));
    }
    rows
}

/// The name that was most likely meant, when it is close enough.
pub fn did_you_mean<'a>(word: &str, commands: &'a [Command]) -> Option<&'a str> {
    let word = word.to_lowercase();
    let near = |name: &str| if word.chars().count() < 3 { None } else { Some(steps(&word, name)).filter(|n| *n <= 1 + word.chars().count() / 5) };
    let shown = commands.iter().filter(|command| !command.help.is_empty());
    let names = shown.flat_map(|command| std::iter::once(&*command.name).chain(command.also.iter().copied()).map(move |name| (name, command)));
    let best = names.filter_map(|(name, command)| Some((near(&name.to_lowercase())?, command))).min_by_key(|(steps, _)| *steps);
    best.map(|(_, command)| &*command.name)
}

/// How many letters have to be put in, taken out, changed or swapped with the next one.
fn steps(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut rows = vec![vec![0; b.len() + 1]; a.len() + 1];
    for i in 0..=a.len() {
        for j in 0..=b.len() {
            rows[i][j] = match (i, j) {
                (0, n) | (n, 0) => n,
                _ => {
                    let change = rows[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]);
                    let mut least = change.min(rows[i - 1][j] + 1).min(rows[i][j - 1] + 1);
                    if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                        least = least.min(rows[i - 2][j - 2] + 1);
                    }
                    least
                }
            };
        }
    }
    rows[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;

    fn list() -> Vec<Command> {
        let one = |name: &'static str, also: &'static [&'static str], help: &'static str| Command { also: Cow::Borrowed(also), ..Command::new(name, help) };
        vec![
            one("model", &["models"], "Choose the model"),
            one("mode", &["permissions"], "What Eva asks before she does it"),
            one("new", &["clear", "reset"], "A new conversation"),
            one("compact", &["shorten", "summary"], "Make the conversation shorter now"),
            one("context", &["room", "window"], "What fills the conversation"),
            one("rename", &["title"], "Give it another name"),
            one("queue", &[], ""),
        ]
    }

    #[test]
    fn a_command_is_found_by_any_part_of_a_word_and_the_nearest_stands_first() {
        let list = list();
        let names = |word: &str| fitting(&list, &[], word).iter().map(|(command, by)| by.map_or(command.name.to_string(), |by| format!("{} ({by})", command.name))).collect::<Vec<_>>().join(" ");
        assert_eq!(names("mode"), "mode model", "a whole name goes before one that only begins with it");
        assert_eq!(names("con"), "context new compact", "then what the help says");
        assert_eq!(names("clear"), "new (clear)");
        assert_eq!(names("short"), "compact (shorten)");
        assert_eq!(names("na"), "rename");
        assert_eq!(names("qu"), "", "one without help is not shown");
        assert_eq!(names("etc"), "", "a path opens no menu");
        assert_eq!(fitting(&list, &[], "").len(), 6);
    }

    #[test]
    fn bare_slash_puts_recently_used_first_then_most_useful_then_list_order() {
        let mut cmds = list();
        cmds[0].often = 10; // model
        cmds[3].often = 5;  // compact
        let recent = vec!["rename".into(), "new".into()];
        let names: Vec<&str> = fitting(&cmds, &recent, "").iter().map(|(c, _)| &*c.name).collect();
        assert_eq!(names, ["rename", "new", "model", "compact", "mode", "context"]);
    }

    #[test]
    fn menu_matches_design_sheet_layout_roles_and_scroll_track() {
        let mut cmds: Vec<Command> = (0..12)
            .map(|i| Command {
                name: Cow::Owned(format!("cmd{i}")),
                help: Cow::Borrowed("Does a thing"),
                ..Command::default()
            })
            .collect();
        cmds[0].name = Cow::Borrowed("model");
        cmds[0].state = Some("Demo 32B · medium".into());
        cmds[1].name = Cow::Borrowed("very-long-command-name");
        cmds[1].help = Cow::Borrowed("Pushes on");

        let matches = fitting(&cmds, &[], "");
        for cols in [80, 120] {
            let rows = view(&matches, &[], false, 0, cols, 8);
            assert_eq!(rows.len(), 9, "8 items + footer");
            // Chosen row: bold Accent on "› " and "/model", state stays normal Role::Text (not bold),
            // 16-cell name column, and thumb at last usable column (cols - 1).
            assert_eq!(width(&rows[0].plain()), cols - 1);
            assert!(rows[0].plain().starts_with("› /model          Demo 32B · medium"));
            assert!(rows[0].plain().ends_with(SCROLL_THUMB));
            assert!(!rows[0].plain().contains("Does a thing"));
            let focus = &rows[0].spans()[0];
            assert_eq!((focus.role, focus.bold), (Role::Accent, true));
            let state = rows[0].spans().iter().find(|s| s.text.contains("Demo 32B")).unwrap();
            assert_eq!((state.role, state.bold), (Role::Text, false));
            let thumb = rows[0].spans().last().unwrap();
            assert_eq!((thumb.role, thumb.text.as_str()), (Role::Accent, SCROLL_THUMB));

            // Longer name (>16 cells) pushes on instead of clipping.
            assert!(rows[1].plain().starts_with("  /very-long-command-name Pushes on"));
            let track = rows[7].spans().last().unwrap();
            assert_eq!((track.role, track.text.as_str()), (Role::Faint, SCROLL_TRACK));

            // Footer starts at column 1 with count and sheet hints.
            assert_eq!(rows[8].plain(), "1 of 12 · ↑↓ choose · Enter select · Esc close");
        }

        // Chosen row with help (no state) keeps help in Role::Dim (not bold, not Accent).
        let rows = view(&matches, &[], false, 1, 80, 8);
        let help = rows[1].spans().iter().find(|s| s.text.contains("Pushes on")).unwrap();
        assert_eq!((help.role, help.bold), (Role::Dim, false));
        assert_eq!(rows[8].plain(), "2 of 12 · ↑↓ choose · Enter select · Esc close");

        // Dark, light, NO_COLOR, and ASCII rendering check.
        static DARK: std::sync::LazyLock<crate::Theme> = std::sync::LazyLock::new(|| crate::Theme::fitting(Some(true)));
        static LIGHT: std::sync::LazyLock<crate::Theme> = std::sync::LazyLock::new(|| crate::Theme::fitting(Some(false)));
        let (dark, light): (&'static crate::Theme, &'static crate::Theme) = (&DARK, &LIGHT);
        for theme in [dark, light] {
            let paint = crate::Paint::new(theme, crate::Depth::True, crate::Signs::Full);
            let rows = view(&matches, &[], false, 0, 120, 8);
            let first = rows[0].paint(paint);
            assert!(first.contains("\x1b[1;38;2;"), "chosen focus/name is bold accent: {first:?}");
            assert!(first.contains("Demo 32B · medium"), "state stays plain text: {first:?}");
        }
        let no_color = crate::Paint::new(dark, crate::Depth::None, crate::Signs::Full);
        let rows = view(&matches, &[], false, 0, 80, 8);
        assert!(rows.iter().all(|r| !r.paint(no_color).contains("38;")), "NO_COLOR has no colour escapes");

        let ascii = crate::Paint::new(dark, crate::Depth::Plain, crate::Signs::Ascii);
        let painted: Vec<String> = rows.iter().map(|r| r.paint(ascii)).collect();
        assert!(painted[0].starts_with("> /model") && painted[0].ends_with('#'), "{painted:?}");
        assert!(painted[7].ends_with('|'), "{painted:?}");
        assert!(painted[8].contains("Up/Down choose - Enter select - Esc close"), "{painted:?}");
        assert!(painted.iter().all(|r| r.is_ascii()), "ASCII menu has no non-ASCII: {painted:?}");
    }

    #[test]
    fn a_slip_of_the_finger_is_understood_and_another_word_is_not() {
        let list = list();
        for (typed, meant) in [("cotnext", Some("context")), ("modle", Some("model")), ("clera", Some("new")), ("ne", None), ("deploy", None)] {
            assert_eq!(did_you_mean(typed, &list), meant, "{typed}");
        }
    }
}

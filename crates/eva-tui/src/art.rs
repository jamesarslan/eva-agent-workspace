//! The picture Eva starts with: her name, drawn with one stroke, and a dot for the answer.

use crate::line::Line;
use crate::signs::Signs;
use crate::theme::Role;
use std::time::Duration;

/// The second text of each pair says when the stroke reaches a cell. `.` is the dot, which comes
/// last.
type Art = &'static [(&'static str, &'static str)];

const BIG: Art = &[
    ("  ▄▟████▙▄    ▗█▙      ▟█▖    ▄▟████▙▄██", "  eeeedddd    iii      ppp    srrrrrqrvv"),
    ("▗██▀▘  ▝▀██▖   ▜█▙    ▟█▛   ▗██▀▘  ▝▀███", "ffeee  dddcc   iii    opp   ssssr  rqqtw"),
    ("██▙▄▄▄▄▄▄▟██    ▜█▌  ▐█▛    ██▘      ▝██", "febaabbbbccc    jjj  ooo    sss      qrw"),
    ("██▛▀▀▀▀▀▀▀▀▘     ▜█▖▗█▛     ██▖      ▗██", "fecaabbbbbcc     kkknnn     ttt      vvx"),
    ("▝██▄▖    ██       ▜██▛      ▝██▄▖  ▗▄███", "ggggh    ..       llmm      ttttt  uuvwx"),
    ("  ▀▜████▛▘        ▝▜▛▘        ▀▜████▛▀█▛", "  gghhhhhh        llmm        ttuuuuuvxx"),
];
const SMALL: Art = &[
    (" ▄█▛▜█▄   ▐▙    ▟▌   ▄█▛▜█▟█", " eeeddd   ii    pp   srrrqsv"),
    ("▟█▄▄▄▄█▙   ▜▙  ▟▛   ▟▛    ▜█", "fdaabbcc   jj  oo   ss    qv"),
    ("▜█▀▀▀▀▀▘    ▜▙▟▛    ▜▙    ▟█", "feaabbbb    kknn    tt    vw"),
    (" ▀█▄▄ ██     ▜▛      ▀█▙▟█▜█", " gghh ..     lm      ttuuuvx"),
];

/// The first letter alone, for the head of a conversation. The last cell is the dot.
pub const MINI: [&str; 3] = ["▄▀▀▄", "█▄▄█", "▀▄▄ ●"];

/// Steps of the opening, and the time between them.
pub const STEPS: usize = 10;
pub const STEP: Duration = Duration::from_millis(66);

/// Which picture a window has room for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picture {
    Big,
    Small,
    /// One row of words.
    None,
}

pub fn picture(columns: usize, height: usize, signs: Signs, wanted: bool) -> Picture {
    match (columns, height) {
        _ if !wanted || signs == Signs::Ascii => Picture::None,
        (80.., 24..) => Picture::Big,
        (60.., 16..) => Picture::Small,
        _ => Picture::None,
    }
}

/// The picture with these facts beside or below it, after `step` of [`STEPS`]. The rows and their
/// places are the same at every step. `name` is the version, `place` the folder.
pub fn start_rows(picture: Picture, step: usize, name: &str, place: &str, more: &[String], columns: usize) -> Vec<Line> {
    let title = || Line::new().with(Role::Strong, "Eva").with(Role::Dim, &format!(" {name}"));
    let art = match picture {
        Picture::Big => BIG,
        Picture::Small => SMALL,
        Picture::None => return vec![title().with(Role::Dim, &format!(" · {place}")).clip(columns.saturating_sub(1))],
    };
    if picture == Picture::Small {
        let mut rows: Vec<Line> = art.iter().map(|row| Line::new().text(" ").and(drawn(row, step, art))).collect();
        rows.push(Line::new());
        rows.push(Line::new().text(" ").and(title()).with(Role::Dim, &format!(" · {place}")).clip(columns.saturating_sub(1)));
        return rows;
    }
    let facts = [None, Some(title()), Some(Line::new().with(Role::Dim, place)), None]
        .into_iter()
        .chain(more.iter().take(2).map(|words| Some(Line::new().with(Role::Dim, words))))
        .chain(std::iter::repeat(None));
    art.iter()
        .zip(facts)
        .map(|(row, fact)| {
            let line = Line::new().text("  ").and(drawn(row, step, art));
            match fact {
                Some(fact) => {
                    let gap = " ".repeat(45usize.saturating_sub(line.width()));
                    line.text(&gap).and(fact).clip(columns.saturating_sub(1))
                }
                None => line,
            }
        })
        .collect()
}

/// One row of the picture. What the stroke has not reached yet is empty.
fn drawn((signs, when): &(&str, &str), step: usize, art: Art) -> Line {
    let last = art.iter().flat_map(|(_, when)| when.bytes()).max().unwrap_or(b'a');
    let letters = usize::from(last - b'a') + 1;
    let reached = letters * step.min(STEPS - 1) / (STEPS - 1);
    let mut line = Line::new();
    for (sign, at) in signs.chars().zip(when.chars()) {
        let there = match at {
            '.' => step >= STEPS,
            at => (at as usize) < 'a' as usize + reached,
        };
        let role = if at == '.' { Role::Accent } else { Role::Strong };
        line = if sign == ' ' || !there { line.text(" ") } else { line.with(role, &sign.to_string()) };
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_is_drawn_stroke_by_stroke_and_the_dot_comes_last() {
        for (art, picture) in [(BIG, Picture::Big), (SMALL, Picture::Small)] {
            assert!(art.iter().all(|(a, b)| a.chars().count() == b.chars().count()));
            assert!(art.iter().all(|(a, b)| a.chars().zip(b.chars()).all(|(a, b)| (a == ' ') == (b == ' '))));
            let cells = |step| -> usize {
                start_rows(picture, step, "", "", &[], 80).iter().map(|r| r.plain().chars().filter(|c| ('▀'..='▟').contains(c)).count()).sum()
            };
            let steps: Vec<usize> = (0..=STEPS).map(cells).collect();
            assert_eq!(steps[0], 0);
            assert!(steps.windows(2).all(|w| w[0] < w[1]), "{steps:?}");
            assert_eq!(steps[STEPS] - steps[STEPS - 1], 2, "the dot");
            let rows = start_rows(picture, 3, "", "", &[], 80).len();
            assert!((0..=STEPS).all(|step| start_rows(picture, step, "", "", &[], 80).len() == rows));
        }
    }

    #[test]
    fn the_start_fits_every_window() {
        let more = ["Last here: Repair the sum".to_string(), "yesterday · /resume".to_string()];
        let words = |columns, height, signs, wanted| {
            let picture = picture(columns, height, signs, wanted);
            let rows = start_rows(picture, STEPS, "0.26", "~/demo-repo, branch main", &more, columns);
            assert!(rows.iter().all(|r| r.width() < columns));
            rows.iter().map(|r| r.plain().trim_end().to_string()).collect::<Vec<_>>()
        };
        assert_eq!(words(80, 24, Signs::Full, true), [
            "    ▄▟████▙▄    ▗█▙      ▟█▖    ▄▟████▙▄██",
            "  ▗██▀▘  ▝▀██▖   ▜█▙    ▟█▛   ▗██▀▘  ▝▀███   Eva 0.26",
            "  ██▙▄▄▄▄▄▄▟██    ▜█▌  ▐█▛    ██▘      ▝██   ~/demo-repo, branch main",
            "  ██▛▀▀▀▀▀▀▀▀▘     ▜█▖▗█▛     ██▖      ▗██",
            "  ▝██▄▖    ██       ▜██▛      ▝██▄▖  ▗▄███   Last here: Repair the sum",
            "    ▀▜████▛▘        ▝▜▛▘        ▀▜████▛▀█▛   yesterday · /resume",
        ]);
        let small = words(60, 24, Signs::Full, true);
        assert_eq!((small.len(), small[5].as_str()), (6, " Eva 0.26 · ~/demo-repo, branch main"));
        let one = ["Eva 0.26 · ~/demo-repo, branch main"];
        assert_eq!(words(59, 24, Signs::Full, true), one);
        assert_eq!(words(80, 15, Signs::Full, true), one);
        assert_eq!(words(120, 50, Signs::Ascii, true), one);
        assert_eq!(words(120, 50, Signs::Full, false), one);
        assert_eq!(words(20, 10, Signs::Full, true), ["Eva 0.26 · ~/demo-…"]);
    }
}

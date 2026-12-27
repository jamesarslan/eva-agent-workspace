//! The status line (footer): what Eva works with, in one row that fits every window.
//!
//! It shows only what is known. A part that is not known is not there.

use crate::bar::{FULL_SOON, NEARLY};
use crate::line::Line;
use crate::signs::BETWEEN;
use crate::text::clip;
use crate::theme::Role;
use std::time::Duration;

/// One fact of the status line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// How early it gives way: the highest number goes first, 0 never goes.
    pub rank: u8,
    /// The longest form first.
    pub forms: Vec<Line>,
    /// Right-aligned at the edge of the row, separated by at least two spaces.
    pub right: bool,
    /// Rank after taking a shorter form, when it should stay longer than its full form.
    pub then_rank: Option<u8>,
}

impl Part {
    pub fn new(rank: u8, forms: Vec<Line>) -> Self {
        Self { rank, forms, right: false, then_rank: None }
    }

    pub fn dim(rank: u8, forms: &[&str]) -> Self {
        let forms = forms.iter().filter(|f| !f.is_empty()).map(|f| Line::new().with(Role::Dim, f)).collect();
        Self { rank, forms, right: false, then_rank: None }
    }

    pub fn right(rank: u8, line: Line) -> Self {
        Self { rank, forms: vec![line], right: true, then_rank: None }
    }
}

/// Minimum blank cells between the left facts and the right-aligned chat name.
const RIGHT_GAP: usize = 2;
/// Minimum cells to keep a shortened chat name before dropping it.
const MIN_RIGHT: usize = 4;

fn current_rank(part: &Part, form: usize) -> u8 {
    if form > 0 { part.then_rank.unwrap_or(part.rank) } else { part.rank }
}

/// The parts in one row. While it is wider than the window, the part with the highest rank takes
/// its shorter form, and goes when it has none. A `right` part sits flush right at `columns - 1`
/// with at least two spaces before it, and is clipped once higher-ranked facts have gone.
pub fn fit(parts: &[Part], columns: usize) -> Line {
    let room = columns.saturating_sub(1);
    if room == 0 {
        return Line::new();
    }
    let mut shown: Vec<(&Part, usize)> = parts.iter().filter(|p| !p.forms.is_empty()).map(|p| (p, 0)).collect();
    loop {
        let mut left = Line::new();
        let mut right: Option<&Line> = None;
        for &(part, form) in &shown {
            if part.right {
                right = Some(&part.forms[form]);
                continue;
            }
            if !left.is_empty() {
                left = left.text(" ").with(Role::Faint, BETWEEN).text(" ");
            }
            left = left.and(part.forms[form].clone());
        }
        match right {
            None if left.width() <= room => return left,
            Some(r) if left.is_empty() && r.width() <= room => {
                let gap = room - r.width();
                return Line::new().text(&" ".repeat(gap)).and(r.clone());
            }
            Some(r) if !left.is_empty() && left.width() + RIGHT_GAP + r.width() <= room => {
                let gap = room - left.width() - r.width();
                return left.text(&" ".repeat(gap)).and(r.clone());
            }
            _ => {}
        }
        let can_go = |(part, form): &(&Part, usize)| current_rank(part, *form) > 0 || form + 1 < part.forms.len();
        let highest = shown.iter().filter(|s| can_go(s)).map(|(p, f)| current_rank(p, *f)).max();
        let Some(at) = highest.and_then(|rank| shown.iter().position(|s| can_go(s) && current_rank(s.0, s.1) == rank)) else {
            return left.clip(room);
        };
        if shown[at].0.right {
            let avail = if left.is_empty() { room } else { room.saturating_sub(left.width() + RIGHT_GAP) };
            if avail >= MIN_RIGHT {
                let short = shown[at].0.forms[shown[at].1].clone().clip(avail);
                let gap = room.saturating_sub(left.width() + short.width());
                return left.text(&" ".repeat(gap)).and(short);
            }
            shown.remove(at);
        } else if shown[at].1 + 1 < shown[at].0.forms.len() {
            shown[at].1 += 1;
        } else {
            shown.remove(at);
        }
    }
}

/// How full the conversation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fullness {
    pub percent: u64,
    /// Counted by Eva, not by the model.
    pub about: bool,
}

/// What the status line can tell. What is empty is not known, or not there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub mode: String,
    /// Eva asks for nothing. Shown in warning colour and never dropped.
    pub all_allowed: bool,
    pub model: String,
    pub effort: String,
    pub context: Option<Fullness>,
    /// Tokens a second.
    pub speed: Option<f64>,
    pub cost: String,
    /// A limit of a plan: its name, and how much of it is used.
    pub limit: Option<(String, u64)>,
    pub helpers: usize,
    /// Sessions at work, for the home screen.
    pub at_work: usize,
    /// Read and written tokens of this conversation.
    pub tokens: Option<(u64, u64)>,
    /// Places at the model server that this Eva uses, and all of them.
    pub places: Option<(u32, u32)>,
    pub folder: String,
    pub branch: String,
    /// The name of the conversation, right-aligned at the edge, up to 60 characters.
    pub title: String,
    /// A line of the person's own. It stands instead of everything but the mode.
    pub own: Option<String>,
}

/// Longer names of a model are cut when room is very short.
const MODEL: usize = 24;
/// Maximum cells for the chat name at the right edge of the footer.
const TITLE_MAX: usize = 60;

impl Status {
    pub fn parts(&self) -> Vec<Part> {
        let mut parts = Vec::new();
        if !self.mode.is_empty() {
            let role = if self.all_allowed { Role::Warn } else { Role::Dim };
            parts.push(Part::new(0, vec![Line::new().with(role, &self.mode)]));
        }
        if let Some(own) = &self.own {
            parts.push(Part::dim(1, &[own]));
            return parts;
        }
        if !self.model.is_empty() {
            let short = clip(&self.model, MODEL);
            let forms = [self.model.as_str(), if self.model == short { "" } else { &short }];
            parts.push(Part::dim(3, &forms));
        }
        if !self.effort.is_empty() {
            parts.push(Part::dim(8, &[&self.effort]));
        }
        if let Some(Fullness { percent, about }) = self.context {
            let percent = percent.min(100);
            let words = format!("{}{percent}% used", if about { "~" } else { "" });
            let role = match percent {
                FULL_SOON.. => Role::Bad,
                NEARLY.. => Role::Warn,
                _ => Role::Dim,
            };
            let rank = if percent >= NEARLY { 1 } else { 6 };
            parts.push(Part::new(rank, vec![Line::new().with(role, &words)]));
        }
        if let Some(speed) = self.speed {
            parts.push(Part::dim(12, &[&per_second(speed)]));
        }
        if !self.cost.is_empty() {
            parts.push(Part::dim(11, &[&self.cost]));
        }
        if let Some((name, used)) = &self.limit {
            let near = *used >= 80;
            let words = format!("{name} {used}% used");
            let role = if near { Role::Warn } else { Role::Dim };
            parts.push(Part::new(if near { 2 } else { 10 }, vec![Line::new().with(role, &words)]));
        }
        if self.at_work > 0 {
            parts.push(Part::dim(4, &[&format!("{} at work", self.at_work)]));
        }
        if let Some((read, written)) = self.tokens {
            parts.push(Part::dim(9, &[&format!("{} in {} out", count(read), count(written))]));
        }
        if self.helpers == 0 {
            if let Some((used, all)) = self.places {
                parts.push(Part::dim(13, &[&format!("Eva uses {used} of {all} places")]));
            }
        }
        match (self.folder.as_str(), self.branch.as_str()) {
            ("", "") => {}
            (folder, "") => parts.push(Part::dim(4, &[folder])),
            ("", branch) => parts.push(Part::dim(7, &[branch])),
            (folder, branch) => parts.push(Part {
                rank: 7,
                forms: vec![
                    Line::new().with(Role::Dim, &format!("{folder} {branch}")),
                    Line::new().with(Role::Dim, folder),
                ],
                right: false,
                then_rank: Some(4),
            }),
        }
        if !self.title.is_empty() {
            let clean = crate::clean(&self.title).replace('\n', " ");
            let clean = clean.trim();
            if !clean.is_empty() {
                let capped = clip(clean, TITLE_MAX);
                parts.push(Part::right(5, Line::new().with(Role::Dim, &capped)));
            }
        }
        parts
    }
}

/// `950`, `2.4k`, `68k`, `1.2M`. Rounded directly to the displayed unit, never twice.
pub fn count(n: u64) -> String {
    let tenths = |t: u64, unit: &str| {
        if t % 10 == 0 { format!("{}{unit}", t / 10) } else { format!("{}.{}{unit}", t / 10, t % 10) }
    };
    match n {
        0..=999 => n.to_string(),
        1_000..=9_949 => tenths((n + 50) / 100, "k"),
        9_950..=999_499 => format!("{}k", (n + 500) / 1_000),
        999_500..=9_949_999 => tenths((n + 50_000) / 100_000, "M"),
        _ => format!("{}M", (n + 500_000) / 1_000_000),
    }
}

pub fn per_second(speed: f64) -> String {
    if speed < 9.95 { format!("{speed:.1} tok/s") } else { format!("{speed:.0} tok/s") }
}

/// `6 s`, `1 min 12 s`, `1 h 4 min`.
pub fn lasted(time: Duration) -> String {
    let s = time.as_secs();
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, min, 0) => format!("{min} min"),
        (0, min, s) => format!("{min} min {s} s"),
        (h, 0, _) => format!("{h} h"),
        (h, min, _) => format!("{h} h {min} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet() -> Status {
        Status {
            mode: "Smart".into(),
            model: "Demo 32B".into(),
            effort: "medium".into(),
            context: Some(Fullness { percent: 18, about: false }),
            tokens: Some((18_000, 2_000)),
            folder: "demo-shop".into(),
            branch: "main".into(),
            title: "Speed up checkout".into(),
            ..Status::default()
        }
    }

    fn status() -> Status {
        Status {
            mode: "Ask for changes".into(),
            model: "Demo 32B".into(),
            effort: "high".into(),
            context: Some(Fullness { percent: 41, about: false }),
            cost: "free".into(),
            tokens: Some((68_000, 2_400)),
            folder: "demo-repo".into(),
            branch: "main".into(),
            ..Status::default()
        }
    }

    fn check(status: &Status, frames: &[(usize, &str)]) {
        for (columns, words) in frames {
            let line = fit(&status.parts(), *columns);
            assert_eq!(line.plain(), *words, "{columns}");
            assert!(line.width() < *columns);
        }
    }

    #[test]
    fn footer_matches_the_design_sheet_and_drop_order() {
        // Exact specimen at 120 and 80 columns.
        check(&sheet(), &[
            (120, "Smart · Demo 32B · medium · 18% used · 18k in 2k out · demo-shop main                                 Speed up checkout"),
            (80,  "Smart · Demo 32B · medium · 18% used · demo-shop main         Speed up checkout"),
            // Drop order: totals -> effort -> branch -> context -> shorten name -> mode stays whole.
            (70,  "Smart · Demo 32B · 18% used · demo-shop main        Speed up checkout"),
            (62,  "Smart · Demo 32B · 18% used · demo-shop     Speed up checkout"),
            (56,  "Smart · Demo 32B · demo-shop          Speed up checkout"),
            (44,  "Smart · Demo 32B · demo-shop  Speed up che…"),
            (30,  "Smart · Demo 32B · demo-shop"),
            (25,  "Smart · Demo 32B"),
            (12,  "Smart"),
        ]);

        // Unnamed chat leaves the right side empty (no trailing spaces).
        let unnamed = Status { title: String::new(), ..sheet() };
        check(&unnamed, &[
            (120, "Smart · Demo 32B · medium · 18% used · 18k in 2k out · demo-shop main"),
        ]);

        // Chat name is capped to 60 cells on one line.
        let long_name = Status { title: "A".repeat(80), ..sheet() };
        let line = fit(&long_name.parts(), 160);
        let right = line.plain().split("  ").last().unwrap().trim().to_string();
        assert_eq!(crate::width(&right), 60);
        assert!(right.ends_with('…'));

        // Normal context is muted ink (Role::Dim), not accented.
        let line = fit(&sheet().parts(), 120);
        let role = |words: &str| line.spans().iter().find(|s| s.text.contains(words)).unwrap().role;
        assert_eq!((role("Smart"), role("18% used"), role("Speed up checkout")), (Role::Dim, Role::Dim, Role::Dim));
    }

    #[test]
    fn the_status_line_gives_way_from_the_least_important_part() {
        let working = Status { speed: Some(74.2), places: Some((3, 4)), ..status() };
        check(&working, &[
            (200, "Ask for changes · Demo 32B · high · 41% used · 74 tok/s · free · 68k in 2.4k out · Eva uses 3 of 4 places · demo-repo main"),
            (120, "Ask for changes · Demo 32B · high · 41% used · 74 tok/s · free · 68k in 2.4k out · demo-repo main"),
            (80,  "Ask for changes · Demo 32B · high · 41% used · 68k in 2.4k out · demo-repo main"),
            (60,  "Ask for changes · Demo 32B · 41% used · demo-repo main"),
            (40,  "Ask for changes · Demo 32B · demo-repo"),
            (20,  "Ask for changes"),
        ]);
        let with_helpers = Status { helpers: 3, ..working };
        check(&with_helpers, &[
            (200, "Ask for changes · Demo 32B · high · 41% used · 74 tok/s · free · 68k in 2.4k out · demo-repo main"),
        ]);
    }

    #[test]
    fn what_needs_attention_stays_longest() {
        let warn_ctx = Status { context: Some(Fullness { percent: 75, about: false }), ..sheet() };
        let line = fit(&warn_ctx.parts(), 120);
        let ctx_role = line.spans().iter().find(|s| s.text.contains("75% used")).unwrap().role;
        assert_eq!(ctx_role, Role::Warn);

        let full = Status {
            mode: "Allow everything".into(),
            all_allowed: true,
            context: Some(Fullness { percent: 92, about: false }),
            cost: "plan".into(),
            limit: Some(("5 hours".into(), 84)),
            tokens: Some((61_000, 2_100)),
            ..status()
        };
        check(&full, &[
            (120, "Allow everything · Demo 32B · high · 92% used · plan · 5 hours 84% used · 61k in 2.1k out · demo-repo main"),
            (80,  "Allow everything · Demo 32B · 92% used · 5 hours 84% used · demo-repo main"),
            (60,  "Allow everything · Demo 32B · 92% used · 5 hours 84% used"),
            (40,  "Allow everything · 92% used"),
        ]);
        let line = fit(&full.parts(), 120);
        let role = |words: &str| line.spans().iter().find(|s| s.text.contains(words)).unwrap().role;
        assert_eq!((role("Allow"), role("92% used"), role("84%"), role("plan")), (Role::Warn, Role::Bad, Role::Warn, Role::Dim));
    }

    #[test]
    fn what_is_not_known_is_not_there() {
        check(&Status::default(), &[(80, "")]);
        let start = Status { context: None, tokens: None, ..status() };
        check(&start, &[(80, "Ask for changes · Demo 32B · high · free · demo-repo main")]);
        let about = Status { context: Some(Fullness { percent: 32, about: true }), branch: String::new(), ..Status::default() };
        check(&about, &[(80, "~32% used")]);
        let long = Status { model: "a-model-with-a-very-long-name-indeed".into(), ..Status::default() };
        check(&long, &[(80, "a-model-with-a-very-long-name-indeed"), (30, "a-model-with-a-very-lon…")]);
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!([0, 950, 999, 1_000, 2_449, 9_949, 9_950, 9_960, 18_457, 18_500, 68_300, 999_400, 999_500, 999_600, 1_240_000, 12_000_000, 18_457_000, 18_500_000].map(count),
            ["0", "950", "999", "1k", "2.4k", "9.9k", "10k", "10k", "18k", "19k", "68k", "999k", "1M", "1M", "1.2M", "12M", "18M", "19M"]);
        assert_eq!([6, 60, 72, 3_600, 3_840, 90_000].map(|s| lasted(Duration::from_secs(s))), ["6 s", "1 min", "1 min 12 s", "1 h", "1 h 4 min", "25 h"]);
        assert_eq!([74.4, 9.99, 3.21].map(per_second), ["74 tok/s", "10 tok/s", "3.2 tok/s"]);
    }
}

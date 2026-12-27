//! The helpers Eva sent out, and what each of them does now.

use super::StepState;
use crate::line::Line;
use crate::signs::{BETWEEN, DONE, FAILED, MARK, OPEN, STOPPED};
use crate::status::lasted;
use crate::text::{clip, width};
use crate::theme::Role;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HelperRow {
    pub id: String,
    pub name: String,
    pub state: StepState,
    /// What it does, as the rest of a sentence that begins with its name.
    pub doing: String,
    pub time: Option<Duration>,
    /// What it was asked to do. Empty when that is not known.
    pub task: String,
    /// The model that works for it, when it is not the one of the conversation.
    pub model: String,
    pub steps: usize,
    /// How full its conversation is, in percent.
    pub filled: Option<u8>,
}

impl HelperRow {
    /// Take over unknown fields from an earlier row of the same helper.
    pub fn keep_from(mut self, before: &Self) -> Self {
        if self.name.is_empty() {
            self.name.clone_from(&before.name);
        }
        if self.task.is_empty() {
            self.task.clone_from(&before.task);
        }
        if self.model.is_empty() {
            self.model.clone_from(&before.model);
        }
        if self.steps == 0 {
            self.steps = before.steps;
        }
        if self.filled.is_none() {
            self.filled = before.filled;
        }
        if self.time.is_none() {
            self.time = before.time;
        }
        self
    }
}

/// Which view a helper row is drawn for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelperRowStyle {
    /// Live crew above the input: sign in col 1, name in col 3, action from col 13, facts right.
    Crew,
    /// Interactive list: two extra cells for `› ` / `  `, then the same layout as [`Self::Crew`].
    List { selected: bool },
    /// Header of an opened helper: name, model and facts on one row.
    Head,
}

/// The hint at the right end of the crew heading row.
const OPEN_HINT: &str = "← open";
/// Maximum layout width for helper blocks (matches DESIGN.md `W = min(120, columns - 1)`).
const MAX_W: usize = 120;
/// Maximum display columns for a helper's name in crew and list rows.
const NAME_MAX: usize = 16;

/// Display width of the longest helper name in `helpers`, with each name capped at 16 columns.
pub fn helper_name_width(helpers: &[HelperRow]) -> usize {
    helpers.iter().map(|h| width(&clip(&h.name, NAME_MAX))).max().unwrap_or(0)
}

/// Bold colour role for a helper's name from its launch-order place, cycling C2, C3, C4, C6.
pub fn helper_role(at: usize) -> Role {
    Role::Helper((at % 4) as u8)
}

/// Plain word for a helper's state.
pub fn helper_state_word(state: StepState) -> &'static str {
    match state {
        StepState::Running => "working",
        StepState::Waiting => "waiting",
        StepState::Done => "done",
        StepState::Failed => "failed",
        StepState::Refused => "stopped",
    }
}

fn state_sign(state: StepState) -> (Role, &'static str) {
    match state {
        StepState::Running => (Role::Accent, OPEN),
        StepState::Waiting => (Role::Dim, OPEN),
        StepState::Done => (Role::Ok, DONE),
        StepState::Failed => (Role::Bad, FAILED),
        StepState::Refused => (Role::Dim, STOPPED),
    }
}

fn clip_to(line: Line, columns: usize) -> Line {
    if columns == usize::MAX { line } else { line.clip(columns.min(MAX_W)) }
}

fn helper_facts(helper: &HelperRow, head: bool) -> Vec<String> {
    let mut facts = Vec::new();
    if head && !helper.model.is_empty() {
        facts.push(helper.model.clone());
    }
    if head && helper.state != StepState::Running {
        facts.push(helper_state_word(helper.state).into());
    }
    if helper.steps > 0 {
        facts.push(format!("{} step{}", helper.steps, if helper.steps == 1 { "" } else { "s" }));
    }
    if let Some(pct) = helper.filled {
        facts.push(format!("{pct}% used"));
    }
    if let Some(time) = helper.time.filter(|t| t.as_secs() > 0) {
        facts.push(lasted(time));
    }
    facts
}

/// The bold C6 heading row for crew (`right = "← open"`) or list (`right = "2 of 4"`).
pub fn helpers_head(helpers: &[HelperRow], right: &str, columns: usize) -> Line {
    let (mut working, mut waiting, mut done, mut failed, mut stopped) = (0, 0, 0, 0, 0);
    for h in helpers {
        match h.state {
            StepState::Running => working += 1,
            StepState::Waiting => waiting += 1,
            StepState::Done => done += 1,
            StepState::Failed => failed += 1,
            StepState::Refused => stopped += 1,
        }
    }
    let mut parts = Vec::new();
    for (n, word) in [
        (working, "working"),
        (waiting, "waiting"),
        (done, "done"),
        (failed, "failed"),
        (stopped, "stopped"),
    ] {
        if n > 0 {
            parts.push(format!("{n} {word}"));
        }
    }
    let sep = format!(" {BETWEEN} ");
    let mut head = Line::new().with(Role::Subheading, "Helpers");
    if !parts.is_empty() {
        head = head.with(Role::Dim, &format!("{sep}{}", parts.join(&sep)));
    }
    if columns == usize::MAX {
        return head;
    }
    let w = columns.min(MAX_W);
    let right_w = width(right);
    // Keep the open key (or list position) when the full breakdown cannot fit.
    if !right.is_empty() && head.width() + 2 + right_w > w && w >= right_w + 9 {
        let room = w - right_w - 2;
        head = Line::new().with(Role::Subheading, "Helpers");
        for (n, word, role) in [
            (failed, "failed", Role::Bad), (waiting, "waiting", Role::Dim), (working, "working", Role::Dim),
            (done, "done", Role::Dim), (stopped, "stopped", Role::Dim),
        ] {
            if n == 0 {
                continue;
            }
            let count = format!("{n} {word}");
            if head.width() + width(&sep) + width(&count) <= room {
                head = head.with(role, &format!("{sep}{count}"));
            } else if head.width() == width("Helpers") {
                head = Line::new().with(role, &count).clip(room);
                break;
            }
        }
    }
    if !right.is_empty() && head.width() + 2 + right_w <= w {
        let gap = w - head.width() - right_w;
        head = head.text(&" ".repeat(gap)).with(Role::Dim, right);
    }
    head.clip(w)
}

/// One helper row for the crew, the interactive list, or the header of an opened helper.
pub fn helper_row(helper: &HelperRow, at: usize, style: HelperRowStyle, columns: usize) -> Line {
    let name_width = width(&clip(&helper.name, NAME_MAX));
    helper_row_aligned(helper, at, style, name_width, columns)
}

/// The same, aligning the action column to `name_width` (from [`helper_name_width`]) plus one space.
pub fn helper_row_aligned(
    helper: &HelperRow,
    at: usize,
    style: HelperRowStyle,
    name_width: usize,
    columns: usize,
) -> Line {
    let role = helper_role(at);
    let sep = format!(" {BETWEEN} ");
    if style == HelperRowStyle::Head {
        let mut line = Line::new().with(role, &helper.name);
        let facts = helper_facts(helper, true);
        if !facts.is_empty() {
            line = line.with(Role::Dim, &format!("{sep}{}", facts.join(&sep)));
        }
        return clip_to(line, columns);
    }
    let prefix = match style {
        HelperRowStyle::Crew => Line::new(),
        HelperRowStyle::List { selected: true } => Line::new().with(Role::Accent, MARK).text(" "),
        HelperRowStyle::List { selected: false } => Line::new().text("  "),
        HelperRowStyle::Head => unreachable!(),
    };
    let (sign_role, sign) = state_sign(helper.state);
    let name = clip(&helper.name, NAME_MAX);
    let name_col = name_width.min(NAME_MAX).max(width(&name));
    let lead = prefix.with(sign_role, sign).text(" ");
    let action_col = lead.width() + name_col + 1;
    let lead = lead.with(role, &name);
    if !matches!(helper.state, StepState::Running | StepState::Waiting) {
        let mut line = lead.with(Role::Dim, &format!("{sep}{}", helper_state_word(helper.state)));
        if let Some(time) = helper.time.filter(|t| t.as_secs() > 0) {
            line = line.with(Role::Dim, &format!("{sep}{}", lasted(time)));
        }
        return clip_to(line, columns);
    }
    let what = if !helper.doing.is_empty() { helper.doing.as_str() } else { helper.task.as_str() };
    let what_role = if helper.state == StepState::Waiting { Role::Dim } else { Role::Text };
    let facts = helper_facts(helper, false).join(&sep);
    let stats = if facts.is_empty() { Line::new() } else { Line::new().with(Role::Dim, &facts) };
    let pad_n = action_col.saturating_sub(lead.width()).max(usize::from(!what.is_empty()));
    let padded = if !what.is_empty() { lead.clone().text(&" ".repeat(pad_n)) } else { lead.clone() };
    let action = if what.is_empty() { Line::new() } else { Line::new().with(what_role, what) };

    if columns == usize::MAX {
        let left = padded.and(action);
        return if stats.is_empty() { left } else { left.text("  ").and(stats) };
    }
    let w = columns.min(MAX_W);
    if stats.is_empty() {
        return padded.and(action).clip(w);
    }
    let stats_w = stats.width();
    if padded.width() + 2 + stats_w <= w {
        let room = w - padded.width() - 2 - stats_w;
        let left = if action.is_empty() { lead } else { padded.and(action.clip(room)) };
        let gap = w.saturating_sub(left.width() + stats_w);
        left.text(&" ".repeat(gap)).and(stats).clip(w)
    } else if lead.width() + 2 + stats_w <= w {
        let gap = w - lead.width() - stats_w;
        lead.text(&" ".repeat(gap)).and(stats).clip(w)
    } else {
        lead.text("  ").and(stats).clip(w)
    }
}

/// The helpers in launch order, in at most `most` rows. With little room they fold into the head.
pub fn helper_rows(helpers: &[HelperRow], most: usize) -> Vec<Line> {
    helper_rows_from(helpers, 0, most, usize::MAX)
}

/// The same, fitted into `columns`, with the key hint at the right end of the heading.
pub fn helper_rows_in(helpers: &[HelperRow], most: usize, columns: usize) -> Vec<Line> {
    helper_rows_from(helpers, 0, most, columns)
}

/// The same, starting helper colour indices at `from` so IDs keep their launch colour across turns.
pub fn helper_rows_from(helpers: &[HelperRow], from: usize, most: usize, columns: usize) -> Vec<Line> {
    if helpers.is_empty() || most == 0 {
        return Vec::new();
    }
    let shown = if most <= 1 {
        0
    } else if helpers.len() < most {
        helpers.len()
    } else {
        most.saturating_sub(2)
    };
    let head = helpers_head(helpers, OPEN_HINT, columns);
    if shown == 0 {
        return vec![head];
    }
    // A row that finished first should not hide a failure or every live
    // helper. Keep launch order and each helper's original colour.
    let visible = if shown == helpers.len() {
        (0..shown).collect()
    } else {
        let mut visible = Vec::with_capacity(shown);
        let first = [
            helpers.iter().rposition(|h| h.state == StepState::Failed),
            helpers.iter().position(|h| h.state == StepState::Running),
            helpers.iter().position(|h| h.state == StepState::Waiting),
        ];
        let active = (0..helpers.len()).filter(|&i| matches!(helpers[i].state, StepState::Running | StepState::Waiting | StepState::Failed));
        for i in first.into_iter().flatten().chain(active).chain((0..helpers.len()).rev()) {
            if visible.len() == shown {
                break;
            }
            if !visible.contains(&i) {
                visible.push(i);
            }
        }
        visible.sort_unstable();
        visible
    };
    let name_w = visible.iter().map(|&i| width(&clip(&helpers[i].name, NAME_MAX))).max().unwrap_or(0);
    let rows = visible.into_iter().map(|i| helper_row_aligned(&helpers[i], from + i, HelperRowStyle::Crew, name_w, columns));
    let more = (shown < helpers.len()).then(|| {
        clip_to(Line::new().with(Role::Dim, &format!("  and {} more", helpers.len() - shown)), columns)
    });
    std::iter::once(head).chain(rows).chain(more).collect()
}

/// One line left in the conversation after the answer when helpers worked on it.
pub fn helpers_end_row(helpers: &[HelperRow], columns: usize) -> Option<Line> {
    helpers_end_row_in(helpers, None, columns)
}

/// The same, using `elapsed` (from first start to last end) when known.
/// Waiting helpers that never began are omitted.
pub fn helpers_end_row_in(helpers: &[HelperRow], elapsed: Option<Duration>, columns: usize) -> Option<Line> {
    let started: Vec<&HelperRow> = helpers.iter().filter(|h| h.state != StepState::Waiting).collect();
    if started.is_empty() {
        return None;
    }
    let w = if columns == usize::MAX { usize::MAX } else { columns.min(MAX_W) };
    let n = started.len();
    let mut count = format!("{n} helper{}", if n == 1 { "" } else { "s" });
    let failed = started.iter().filter(|h| h.state == StepState::Failed).count();
    if failed > 0 {
        count.push_str(&format!(" {BETWEEN} {failed} failed"));
    }
    let steps: usize = started.iter().map(|h| h.steps).sum();
    let max_each = started.iter().filter_map(|h| h.time).max();
    let time = match (elapsed, max_each) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
    .filter(|t| t.as_secs() > 0);
    let show = if n == 1 { "← shows it" } else { "← shows them" };
    let show = if width(&count) + 3 + width(show) > w { OPEN_HINT } else { show };
    let mut middle = Vec::new();
    if steps > 0 {
        middle.push(format!("{steps} step{}", if steps == 1 { "" } else { "s" }));
    }
    if let Some(time) = time {
        middle.push(lasted(time));
    }
    let sep = format!(" {BETWEEN} ");
    loop {
        let mut parts = vec![count.clone()];
        parts.extend(middle.iter().cloned());
        parts.push(show.into());
        let line = Line::new().with(Role::Dim, &parts.join(&sep));
        if line.width() <= w || middle.is_empty() {
            return Some(clip_to(line, w));
        }
        middle.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Depth, Paint, Signs, Theme};
    use std::sync::LazyLock;

    fn sample_four() -> Vec<HelperRow> {
        let mk = |id: &str, name: &str, state, doing: &str, steps, filled, secs| HelperRow {
            id: id.into(),
            name: name.into(),
            state,
            doing: doing.into(),
            time: Some(Duration::from_secs(secs)),
            task: String::new(),
            model: "Demo 32B".into(),
            steps,
            filled: Some(filled),
        };
        vec![
            mk("h1", "Rates", StepState::Running, "Tracing requests to the carrier", 5, 16, 23),
            mk("h2", "Payments", StepState::Running, "Comparing card checks", 3, 11, 20),
            mk("h3", "Cart", StepState::Done, "done", 2, 8, 12),
            mk("h4", "Tests", StepState::Running, "Running checkout tests", 4, 14, 19),
        ]
    }

    #[test]
    fn crew_matches_design_reference_at_80_and_120_columns() {
        let rows = sample_four();
        // 120 columns -> W = 119
        let at120: Vec<String> = helper_rows_in(&rows, 5, 119).iter().map(Line::plain).collect();
        assert_eq!(at120, [
            "Helpers · 3 working · 1 done                                                                                     ← open",
            "○ Rates    Tracing requests to the carrier                                                    5 steps · 16% used · 23 s",
            "○ Payments Comparing card checks                                                              3 steps · 11% used · 20 s",
            "✓ Cart · done · 12 s",
            "○ Tests    Running checkout tests                                                             4 steps · 14% used · 19 s",
        ]);
        // 80 columns -> W = 79
        let at80: Vec<String> = helper_rows_in(&rows, 5, 79).iter().map(Line::plain).collect();
        assert_eq!(at80, [
            "Helpers · 3 working · 1 done                                             ← open",
            "○ Rates    Tracing requests to the carrier            5 steps · 16% used · 23 s",
            "○ Payments Comparing card checks                      3 steps · 11% used · 20 s",
            "✓ Cart · done · 12 s",
            "○ Tests    Running checkout tests                     4 steps · 14% used · 19 s",
        ]);
        // Launch order is kept (Cart stays 3rd), head is bold C6, names cycle C2, C3, C4, C6.
        let lines = helper_rows_in(&rows, 5, 79);
        assert_eq!(lines[0].spans()[0].role, Role::Subheading);
        assert_eq!(lines[1].spans()[0].role, Role::Accent);
        assert_eq!(lines[1].spans()[2].role, helper_role(0));
        assert_eq!(lines[2].spans()[2].role, helper_role(1));
        assert_eq!(lines[3].spans()[2].role, helper_role(2));
        assert_eq!(lines[4].spans()[2].role, helper_role(3));
        assert_eq!(helper_role(4), helper_role(0));
    }

    #[test]
    fn list_and_head_use_the_same_row_function() {
        let rows = sample_four();
        let name_w = helper_name_width(&rows);
        let list80: Vec<String> = std::iter::once(helpers_head(&rows, "2 of 4", 79))
            .chain(rows.iter().enumerate().map(|(i, h)| helper_row_aligned(h, i, HelperRowStyle::List { selected: i == 1 }, name_w, 79)))
            .map(|l| l.plain())
            .collect();
        assert_eq!(list80, [
            "Helpers · 3 working · 1 done                                             2 of 4",
            "  ○ Rates    Tracing requests to the carrier          5 steps · 16% used · 23 s",
            "› ○ Payments Comparing card checks                    3 steps · 11% used · 20 s",
            "  ✓ Cart · done · 12 s",
            "  ○ Tests    Running checkout tests                   4 steps · 14% used · 19 s",
        ]);
        assert_eq!(
            helper_row(&rows[1], 1, HelperRowStyle::Head, 79).plain(),
            "Payments · Demo 32B · 3 steps · 11% used · 20 s"
        );
    }

    #[test]
    fn helper_rows_fold_keep_launch_order_and_clip_action_before_facts() {
        let helper = |name: &str, state, doing: &str, s| HelperRow {
            id: name.into(), name: name.into(), state, doing: doing.into(), time: Some(Duration::from_secs(s)), ..HelperRow::default()
        };
        let all = [
            helper("Reviewer", StepState::Done, "is done", 240),
            helper("Scout", StepState::Running, "reads docs/prices.md", 41),
            helper("Writer", StepState::Waiting, "waits for a free place", 0),
        ];
        let words = |most| helper_rows(&all, most).iter().map(Line::plain).collect::<Vec<_>>();
        assert_eq!(words(5), [
            "Helpers · 1 working · 1 waiting · 1 done",
            "✓ Reviewer · done · 4 min",
            "○ Scout    reads docs/prices.md  41 s",
            "○ Writer   waits for a free place",
        ]);
        assert_eq!(words(2), ["Helpers · 1 working · 1 waiting · 1 done"]);
        let many: Vec<HelperRow> = (1..=6).map(|n| helper(&format!("H{n}"), StepState::Running, "works", 0)).collect();
        assert_eq!(helper_rows(&many, 5).iter().map(Line::plain).collect::<Vec<_>>(), [
            "Helpers · 6 working",
            "○ H1 works",
            "○ H2 works",
            "○ H3 works",
            "  and 3 more",
        ]);

        // Long action is clipped with … while facts remain whole at the right with >=2 spaces gap.
        let long = [HelperRow {
            id: "h1".into(),
            name: "Benchmarks".into(),
            state: StepState::Running,
            doing: "reads crates/eva-tui/src/panels/very_long_module_name.rs".into(),
            steps: 9,
            filled: Some(42),
            time: Some(Duration::from_secs(240)),
            ..HelperRow::default()
        }];
        let shown = helper_rows_in(&long, 5, 79);
        assert_eq!(shown[0].width(), 79);
        assert_eq!(shown[1].width(), 79);
        assert!(shown[1].plain().ends_with("  9 steps · 42% used · 4 min"), "{}", shown[1].plain());
        assert!(shown[1].plain().contains('…'), "{}", shown[1].plain());
    }

    #[test]
    fn folded_helper_rows_keep_live_work_and_failures_visible_in_launch_order() {
        let row = |name: &str, state| HelperRow { id: name.into(), name: name.into(), state, ..HelperRow::default() };
        let crew = [
            row("Earlier", StepState::Done), row("Stopped", StepState::Refused), row("Other", StepState::Done),
            row("Queue", StepState::Waiting), row("Tests", StepState::Failed), row("Review", StepState::Running),
        ];
        let lines = helper_rows_from(&crew, 2, 5, 30);
        assert!(lines[0].plain().starts_with("Helpers · 1 failed") && lines[0].plain().ends_with("← open"));
        for (offset, line) in lines[1..4].iter().enumerate() {
            let at = offset + 3;
            assert!(line.spans().iter().any(|span| span.role == helper_role(2 + at) && span.text == crew[at].name));
        }
        assert_eq!(lines[4].plain(), "  and 3 more");
        for width in [18, 24, 30, 45, 80] {
            let rows = helper_rows_in(&crew, 1, width);
            assert!(rows[0].plain().contains("1 failed") && rows[0].plain().ends_with("← open") && rows[0].width() <= width);
        }
    }

    #[test]
    fn dark_light_no_color_and_ascii_render_cleanly() {
        static NIGHT: LazyLock<Theme> = LazyLock::new(|| Theme::built_in("night", true).unwrap());
        static PAPER: LazyLock<Theme> = LazyLock::new(|| Theme::built_in("paper", false).unwrap());
        let rows = sample_four();
        let line = helper_row(&rows[0], 0, HelperRowStyle::Crew, 79);
        // Dark and light emit bold 24-bit foreground for the helper's name only.
        for theme in [&*NIGHT, &*PAPER] {
            let painted = line.paint(Paint::new(theme, Depth::True, Signs::Full));
            assert!(painted.contains("\x1b[1;38;2;"), "name must be bold coloured: {painted:?}");
        }
        // NO_COLOR emits no 38; foreground colour codes.
        let no_color = line.paint(Paint::new(&NIGHT, Depth::None, Signs::Full));
        assert!(!no_color.contains("38;"), "{no_color:?}");
        // ASCII substitutes ○, ✓, –, ←, · cleanly.
        let ascii_paint = Paint::new(&NIGHT, Depth::Plain, Signs::Ascii);
        assert!(line.paint(ascii_paint).starts_with("o Rates"));
        let done = helper_row(&rows[2], 2, HelperRowStyle::Crew, 79).paint(ascii_paint);
        assert_eq!(done, "+ Cart - done - 12 s");
        let stopped = HelperRow { id: "s".into(), name: "Cart".into(), state: StepState::Refused, ..HelperRow::default() };
        assert_eq!(helper_row(&stopped, 2, HelperRowStyle::Crew, 79).plain(), "– Cart · stopped");
        assert_eq!(helper_row(&stopped, 2, HelperRowStyle::Crew, 79).paint(ascii_paint), "- Cart - stopped");
        let failed = HelperRow { id: "f".into(), name: "Cart".into(), state: StepState::Failed, ..HelperRow::default() };
        assert_eq!(helper_row(&failed, 2, HelperRowStyle::Crew, 79).plain(), "× Cart · failed");
        assert_eq!(helper_row(&failed, 2, HelperRowStyle::Crew, 79).spans()[0].role, Role::Bad);
        assert_eq!(helper_row(&failed, 2, HelperRowStyle::Crew, 79).paint(ascii_paint), "x Cart - failed");
        assert!(helpers_head(&rows, OPEN_HINT, 79).paint(ascii_paint).ends_with("< open"));
    }

    #[test]
    fn keep_from_takes_only_unknown_fields() {
        let before = HelperRow {
            id: "h1".into(),
            name: "Rates".into(),
            state: StepState::Running,
            doing: "reads a.rs".into(),
            time: Some(Duration::from_secs(12)),
            task: "Trace carrier".into(),
            model: "Demo 32B".into(),
            steps: 3,
            filled: Some(15),
        };
        let update = HelperRow { id: "h1".into(), state: StepState::Done, doing: "done".into(), ..HelperRow::default() };
        let merged = update.keep_from(&before);
        assert_eq!(merged.name, "Rates");
        assert_eq!(merged.task, "Trace carrier");
        assert_eq!(merged.model, "Demo 32B");
        assert_eq!(merged.steps, 3);
        assert_eq!(merged.filled, Some(15));
        assert_eq!(merged.time, Some(Duration::from_secs(12)));
        assert_eq!(merged.state, StepState::Done);
        assert_eq!(merged.doing, "done");
    }

    #[test]
    fn head_counts_stopped_and_failed_separately_without_zeros() {
        let row = |name: &str, state| HelperRow { id: name.into(), name: name.into(), state, ..HelperRow::default() };
        let mixed = [
            row("A", StepState::Running),
            row("B", StepState::Running),
            row("C", StepState::Done),
            row("D", StepState::Refused),
        ];
        assert_eq!(helpers_head(&mixed, "", usize::MAX).plain(), "Helpers · 2 working · 1 done · 1 stopped");

        let with_failed = [
            row("A", StepState::Running),
            row("B", StepState::Waiting),
            row("C", StepState::Waiting),
            row("D", StepState::Failed),
        ];
        assert_eq!(helpers_head(&with_failed, "", usize::MAX).plain(), "Helpers · 1 working · 2 waiting · 1 failed");

        let serial = [
            row("Benchmarks", StepState::Running),
            row("Prices", StepState::Waiting),
            row("Licences", StepState::Waiting),
            row("Speed", StepState::Waiting),
        ];
        assert_eq!(helpers_head(&serial, "", usize::MAX).plain(), "Helpers · 1 working · 3 waiting");
    }

    #[test]
    fn helpers_end_row_formats_and_omits_unknowns() {
        let one = |steps, secs: Option<u64>| HelperRow { id: "h".into(), name: "A".into(), state: StepState::Done, steps, time: secs.map(Duration::from_secs), ..HelperRow::default() };
        let four = [one(5, Some(48)), one(3, Some(20)), one(6, Some(12)), one(4, Some(19))];
        assert_eq!(helpers_end_row(&four, 119).unwrap().plain(), "4 helpers · 18 steps · 48 s · ← shows them");
        assert_eq!(
            helpers_end_row_in(&four, Some(Duration::from_secs(73)), 119).unwrap().plain(),
            "4 helpers · 18 steps · 1 min 13 s · ← shows them"
        );
        let waiting = HelperRow { id: "w".into(), name: "Prices".into(), state: StepState::Waiting, doing: "waits for its turn".into(), ..HelperRow::default() };
        assert_eq!(helpers_end_row(&[one(2, Some(12)), waiting.clone()], 80).unwrap().plain(), "1 helper · 2 steps · 12 s · ← shows it");
        assert_eq!(helpers_end_row(&[waiting], 80), None);
        assert_eq!(helpers_end_row(&[one(0, None)], 80).unwrap().plain(), "1 helper · ← shows it");
        let mixed = [one(2, None), HelperRow { state: StepState::Failed, ..one(1, Some(4)) }];
        assert_eq!(helpers_end_row(&mixed, 80).unwrap().plain(), "2 helpers · 1 failed · 3 steps · 4 s · ← shows them");
        assert_eq!(helpers_end_row(&mixed, 30).unwrap().plain(), "2 helpers · 1 failed · ← open");
        assert_eq!(helpers_end_row(&[], 80), None);
    }

    #[test]
    fn action_column_aligns_to_longest_name_capped_at_sixteen() {
        let mk = |name: &str| HelperRow {
            id: name.into(),
            name: name.into(),
            state: StepState::Running,
            doing: "thinks".into(),
            ..HelperRow::default()
        };
        let rows = [mk("Benchmarks"), mk("Prices")];
        let lines: Vec<String> = helper_rows(&rows, 5).iter().map(Line::plain).collect();
        assert_eq!(lines[1], "○ Benchmarks thinks");
        assert_eq!(lines[2], "○ Prices     thinks");

        // Names longer than 16 columns are cut at 16 and align all rows to 16 + 1 space.
        let wide = [mk("VeryLongHelperNameHere"), mk("Prices")];
        let wide_lines: Vec<String> = helper_rows(&wide, 5).iter().map(Line::plain).collect();
        assert_eq!(wide_lines[1], "○ VeryLongHelperN… thinks");
        assert_eq!(wide_lines[2], "○ Prices           thinks");
        let col = |line: &str| width(&line[..line.find("thinks").unwrap()]);
        assert_eq!(col(&wide_lines[1]), col(&wide_lines[2]));
    }
}

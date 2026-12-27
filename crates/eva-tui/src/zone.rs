//! The live rows around the input: plan, helpers, the work line, waiting messages, the status
//! line. What there is no room for gives way in a fixed order.

use crate::bar::bar;
use crate::line::Line;
use crate::motion::Motion;
use crate::panels::{helper_rows_from, plan_rows, HelperRow, PlanItem, PlanState};
use crate::signs::{BETWEEN, DOT, EMPTY, OPEN};
use crate::status::{count, fit, lasted, Part};
use crate::text::clip;
use crate::theme::Role;
use crate::motion::beat;
use std::time::{Duration, Instant};

/// Without a word from the model for this long, the dot stands still and says so.
pub const QUIET: Duration = Duration::from_secs(10);
/// After this long, the working row also says what comes next in the plan.
const NEXT_AFTER: Duration = Duration::from_secs(3);
/// How seconds are counted when nothing should move.
const SLOWLY: u64 = 10;

/// What comes next in `plan` after the step under way.
pub fn next_in_plan(plan: &[PlanItem]) -> Option<&str> {
    let after = plan.iter().position(|item| item.state == PlanState::Now).map(|at| at + 1).unwrap_or(0);
    plan[after..]
        .iter()
        .chain(plan[..after].iter())
        .find(|item| item.state == PlanState::Open && !item.text.trim().is_empty())
        .map(|item| item.text.as_str())
}

/// What Eva is at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Doing {
    Thinking,
    /// The model reads the conversation: so many tokens of so many.
    Reading { done: u64, total: u64 },
    /// Nothing can go on until this is over. The whole words.
    Waiting(String),
    /// The model has not said anything for a while.
    Quiet,
    /// A step runs. The words say which.
    Step(String),
    /// So many steps run side by side.
    Steps(usize),
    Helpers,
    /// The answer comes in. The text itself moves, so the dot stands.
    Writing,
    /// Something short. The dot stands.
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Work {
    pub doing: Doing,
    pub since: Instant,
    /// When the model or a step was last heard.
    pub heard: Instant,
    /// Which key stops it. Empty when none does.
    pub stop: &'static str,
}

impl Work {
    /// Something short that no key stops.
    pub fn short(words: &str, now: Instant) -> Self {
        Self { doing: Doing::Other(words.into()), since: now, heard: now, stop: "" }
    }

    /// For how long nothing was heard, when that is worth a word.
    fn silent(&self, now: Instant) -> Option<Duration> {
        let silent = now.saturating_duration_since(self.heard);
        match self.doing {
            Doing::Quiet => Some(silent),
            Doing::Thinking | Doing::Reading { .. } => Some(silent).filter(|s| *s >= QUIET),
            _ => None,
        }
    }

    fn moves(&self, now: Instant) -> bool {
        matches!(self.doing, Doing::Thinking | Doing::Reading { .. } | Doing::Step(_) | Doing::Steps(_) | Doing::Helpers) && self.silent(now).is_none()
    }

    /// Until the row looks different.
    fn next(&self, now: Instant, motion: Motion) -> Duration {
        let gone = now.saturating_duration_since(self.since);
        let until = |every: Duration| {
            let every = every.as_millis().max(1);
            Duration::from_millis((every - gone.as_millis() % every) as u64)
        };
        let seconds = until(Duration::from_secs(if motion == Motion::Full { 1 } else { SLOWLY }));
        if motion == Motion::Full && self.moves(now) { until(beat()) } else { seconds }
    }

    pub fn line(&self, now: Instant, motion: Motion, columns: usize) -> Line {
        self.line_with(now, motion, columns, None, true)
    }

    pub fn line_with_next(&self, now: Instant, motion: Motion, columns: usize, next: Option<&str>) -> Line {
        self.line_with(now, motion, columns, next, true)
    }

    pub fn line_with(&self, now: Instant, motion: Motion, columns: usize, next: Option<&str>, show_stop: bool) -> Line {
        let room = columns.saturating_sub(1);
        let counted = |time: Duration| {
            let s = time.as_secs();
            Duration::from_secs(if motion == Motion::Full { s } else { s - s % SLOWLY })
        };
        let time = counted(now.saturating_duration_since(self.since));
        let silent = self.silent(now);
        let waits = matches!(self.doing, Doing::Waiting(_)) || silent.is_some();
        let sign = if waits {
            Line::new().with(Role::Dim, OPEN)
        } else if motion != Motion::Full {
            Line::new().with(Role::Accent, DOT)
        } else {
            let steps = now.saturating_duration_since(self.since).as_millis() / beat().as_millis();
            let at = if self.moves(now) { [0, 1, 2, 1][(steps % 4) as usize] } else { 1 };
            let part = |n: usize| Line::new().with(Role::Faint, &EMPTY.repeat(n));
            part(at).with(Role::Accent, DOT).and(part(2 - at))
        };
        let mut facts = Vec::new();
        let dim = |s: &str| Line::new().with(Role::Dim, s);
        let words = match (&self.doing, silent) {
            // The words hold the seconds already.
            (_, Some(silent)) => dim(&format!("No word from the model for {}", lasted(counted(silent).max(QUIET)))),
            (Doing::Thinking | Doing::Quiet, _) => dim("Thinking"),
            (Doing::Reading { done, total }, _) => {
                let percent = if *total == 0 {
                    0
                } else {
                    ((u128::from(*done.min(total)) * 100 + u128::from(*total) / 2) / u128::from(*total)) as u64
                };
                dim("Reading  ").and(bar(percent, 10)).with(Role::Dim, &format!(" {percent}% of {} tokens", count(*total)))
            }
            (Doing::Waiting(words) | Doing::Step(words) | Doing::Other(words), _) => dim(words),
            (Doing::Steps(n), _) => dim(&format!("Running {n} steps")),
            (Doing::Helpers, _) => dim("Waiting for the helpers"),
            (Doing::Writing, _) => dim("Writing"),
        };
        let lead = sign.text(" ");
        if silent.is_none() && time.as_secs() > 0 {
            facts.push(lasted(time));
        }
        if show_stop && !self.stop.is_empty() {
            facts.push(self.stop.to_string());
        }
        // When working for longer than a few seconds, show what comes next in the plan if it fits.
        if silent.is_none() && time >= NEXT_AFTER {
            if let Some(raw) = next {
                let clean = crate::clean(raw).replace('\n', " ");
                let clean = clean.trim();
                if !clean.is_empty() {
                    let base_tail: usize = facts.iter().map(|fact| Line::new().text(&format!(" {BETWEEN} {fact}")).width()).sum();
                    let free = room.saturating_sub(lead.width() + words.width() + base_tail);
                    let prefix_width = Line::new().text(&format!(" {BETWEEN} next ")).width();
                    if free >= prefix_width + 8 {
                        let at = usize::from(time.as_secs() > 0);
                        facts.insert(at, format!("next {}", clip(clean, free - prefix_width)));
                    }
                }
            }
        }
        let mut tail = Line::new();
        for fact in facts {
            tail = tail.with(Role::Dim, &format!(" {BETWEEN} {fact}"));
        }
        // Long words give way to the time and the key, as long as they can still be understood.
        let left = room.saturating_sub(lead.width() + tail.width());
        if left >= 12 || words.width() <= left {
            lead.and(words.clip(left)).and(tail).clip(room)
        } else {
            lead.and(words).and(tail).clip(room)
        }
    }

    /// The same as a sentence, for a screen that is never drawn again. Text that comes in says it
    /// by itself.
    pub fn sentence(&self) -> String {
        self.sentence_with(None)
    }

    pub fn sentence_with(&self, next: Option<&str>) -> String {
        let words = match &self.doing {
            Doing::Writing => return String::new(),
            Doing::Thinking => "Eva is thinking".into(),
            Doing::Reading { total, .. } => format!("The model reads {} tokens", count(*total)),
            Doing::Quiet => "No word from the model".into(),
            Doing::Steps(n) => format!("Running {n} steps"),
            Doing::Helpers => "Waiting for the helpers".into(),
            Doing::Waiting(words) | Doing::Step(words) | Doing::Other(words) => words.trim_end_matches(['.', '…']).to_string(),
        };
        let next = next.map(|n| crate::clean(n).replace('\n', " "));
        match next.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            Some(next) => format!("{words}. Next: {}.", next.trim_end_matches(['.', '…'])),
            None => format!("{words}."),
        }
    }
}

/// How much of the plan shows. Ctrl+T goes from one to the next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlanAs {
    #[default]
    List,
    Row,
    Nothing,
}

/// The live rows, except the input. A field that is empty takes no row.
#[derive(Clone, Debug, Default)]
pub struct Zone {
    pub plan: Vec<PlanItem>,
    pub plan_as: PlanAs,
    pub helpers: Vec<HelperRow>,
    /// Launch-order offset of `helpers[0]` in the conversation, so colours stay tied to IDs.
    pub helpers_from: usize,
    /// Steps that run side by side.
    pub side: Vec<Line>,
    pub work: Option<Work>,
    /// Messages that Eva reads next.
    pub waiting: Vec<String>,
    /// Enter and Up can act on these messages while the prompt is empty.
    pub waiting_keys: bool,
    pub status: Vec<Part>,
}

const PLAN: usize = 7;
const HELPERS: usize = 5;
/// Minimum conversation lines that must stay visible to show more than the crew heading row.
const MIN_HISTORY_FOR_HELPERS: usize = 6;
const SIDE: usize = 3;
const WAITING: usize = 3;
/// Where the note about the keys of a waiting message begins, at least.
const AFTER: &str = "   (after this work)";

/// The rows above the input and the row below it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Around {
    pub above: Vec<Line>,
    pub status: Option<Line>,
}

impl Zone {
    /// The next way to show the plan.
    pub fn next_plan(&mut self) {
        self.plan_as = match self.plan_as {
            PlanAs::List => PlanAs::Row,
            PlanAs::Row => PlanAs::Nothing,
            PlanAs::Nothing => PlanAs::List,
        };
    }

    /// When the rows look different by themselves. `None` when they never do.
    pub fn next(&self, now: Instant, motion: Motion) -> Option<Duration> {
        self.work.as_ref().filter(|_| motion != Motion::Words).map(|work| work.next(now, motion))
    }

    /// Everything around an input of `input` rows. `keeps` says that the status line tells
    /// something the person must see, so it goes last. The work line always stays.
    pub fn around(&self, now: Instant, motion: Motion, columns: usize, height: usize, input: usize) -> Around {
        self.around_with(now, motion, columns, height, input, false, false)
    }

    pub(crate) fn around_with(
        &self,
        now: Instant,
        motion: Motion,
        columns: usize,
        height: usize,
        input: usize,
        hide_stop: bool,
        empty_prompt: bool,
    ) -> Around {
        let room = columns.saturating_sub(1);
        // At most half the window, and at least the input and one more row.
        let most = (height / 2).max(input + 1).min(height.saturating_sub(1).max(1));
        let clip = |rows: Vec<Line>| -> Vec<Line> { rows.into_iter().map(|row| row.clip(room)).collect() };
        let rows = match self.plan_as {
            PlanAs::List => PLAN,
            PlanAs::Row => 1,
            PlanAs::Nothing => 0,
        };
        let mut plan = clip(plan_rows(&self.plan, rows));
        let mut helpers = clip(helper_rows_from(&self.helpers, self.helpers_from, HELPERS, room));
        let mut side = clip(self.side.iter().take(SIDE).cloned().collect());
        let next = next_in_plan(&self.plan);
        let work: Vec<Line> = self.work.iter().map(|work| work.line_with(now, motion, columns, next, !hide_stop)).collect();
        let keys = empty_prompt && self.waiting_keys;
        let mut waiting = self.waiting_rows(columns, WAITING, keys);
        let line = fit(&self.status, columns);
        let mut status = (!line.is_empty()).then_some(line);
        let keep = self.warning();
        let size = |plan: &[Line], helpers: &[Line], side: &[Line], waiting: &[Line], status: &Option<Line>| {
            plan.len() + helpers.len() + side.len() + work.len() + waiting.len() + usize::from(status.is_some()) + input
        };
        for step in 0..8 {
            if size(&plan, &helpers, &side, &waiting, &status) <= most {
                break;
            }
            match step {
                0 => side.clear(),
                1 => helpers = clip(helper_rows_from(&self.helpers, self.helpers_from, 1, room)),
                2 => plan = clip(plan_rows(&self.plan, rows.min(1))),
                3 => waiting = self.waiting_rows(columns, 1, keys),
                4 if keep.is_none() => status = None,
                5 => plan.clear(),
                6 => helpers.clear(),
                7 => {
                    // Only what must be seen is left of the status line.
                    status = keep.map(|part| fit(std::slice::from_ref(part), columns));
                    if size(&plan, &helpers, &side, &waiting, &status) > most {
                        waiting.clear();
                    }
                }
                _ => {}
            }
        }
        if helpers.len() > 1 && height.saturating_sub(size(&plan, &helpers, &side, &waiting, &status)) < MIN_HISTORY_FOR_HELPERS {
            helpers = clip(helper_rows_from(&self.helpers, self.helpers_from, 1, room));
        }
        let above = [plan, helpers, side, work, waiting].concat();
        Around { above, status }
    }

    fn warning(&self) -> Option<&Part> {
        self.status.iter().find(|part| part.rank == 0 && part.forms.iter().any(|form| form.spans().iter().any(|s| s.role == Role::Warn)))
    }

    /// The part of the status line that the person must always see.
    pub(crate) fn must_be_seen(&self) -> Option<&Line> {
        self.warning()?.forms.first()
    }

    fn waiting_rows(&self, columns: usize, most: usize, keys: bool) -> Vec<Line> {
        let Some(first) = self.waiting.first() else { return Vec::new() };
        let room = columns.saturating_sub(1);
        let row = |text: &str, first: bool, more: &str| {
            let hint = if first && keys {
                ["   Enter send after step · ↑ edit last", "   Enter send after step", "   Enter steer"]
                    .into_iter()
                    .find(|hint| crate::width(hint) + more.len() + 12 <= room)
                    .unwrap_or("")
            } else if first && more.is_empty() {
                AFTER
            } else {
                ""
            };
            let tail = Line::new().with(Role::Dim, more).with(Role::Dim, hint);
            let left = room.saturating_sub(tail.width());
            let words = Line::new().with(Role::Dim, &format!("  Then: {}", text.split_whitespace().collect::<Vec<_>>().join(" ")));
            if left < 12 || (!keys && left < 20) { words.clip(room) } else { words.clip(left).and(tail) }
        };
        if most == 1 && self.waiting.len() > 1 {
            return vec![row(first, true, &format!(" and {} more", self.waiting.len() - 1))];
        }
        let mut rows: Vec<Line> =
            self.waiting.iter().take(most).enumerate().map(|(n, text)| row(text, n == 0, "")).collect();
        if self.waiting.len() > most {
            rows.push(Line::new().with(Role::Dim, &format!("  and {} more", self.waiting.len() - most)));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::{PlanState, StepState};
    use crate::status::{Fullness, Status};

    fn work(doing: Doing, since: Instant) -> Work {
        Work { doing, since, heard: since, stop: "Esc stops" }
    }

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn the_dot_moves_while_something_is_heard_and_stands_when_not() {
        let start = Instant::now();
        let thinking = work(Doing::Thinking, start);
        let row = |ms| thinking.line(at(start, ms), Motion::Full, 80).plain();
        assert_eq!([0, 125, 250, 375, 500].map(row), ["●── Thinking · Esc stops", "─●─ Thinking · Esc stops", "──● Thinking · Esc stops", "─●─ Thinking · Esc stops", "●── Thinking · Esc stops"]);
        assert_eq!(row(6_125), "─●─ Thinking · 6 s · Esc stops");
        assert_eq!(row(14_000), "○ No word from the model for 14 s · Esc stops");
        let still = |ms| thinking.line(at(start, ms), Motion::Still, 80).plain();
        assert_eq!([400, 9_000, 14_000].map(still), ["● Thinking · Esc stops", "● Thinking · Esc stops", "○ No word from the model for 10 s · Esc stops"]);
        let step = work(Doing::Step("Running cargo test".into()), start);
        assert_eq!(step.line(at(start, 72_000), Motion::Full, 80).plain(), "●── Running cargo test · 1 min 12 s · Esc stops", "a step may be quiet");
        let writing = work(Doing::Other("Writing".into()), start);
        assert_eq!([0, 130, 260].map(|ms| writing.line(at(start, ms), Motion::Full, 80).plain()), ["─●─ Writing · Esc stops"; 3]);
    }

    #[test]
    fn a_row_says_when_it_looks_different() {
        let start = Instant::now();
        let next = |doing, ms, motion| work(doing, start).next(at(start, ms), motion).as_millis();
        assert_eq!(next(Doing::Thinking, 1_000, Motion::Full), 125);
        assert_eq!(next(Doing::Thinking, 1_100, Motion::Full), 25);
        assert_eq!(next(Doing::Other("Writing".into()), 1_100, Motion::Full), 900);
        assert_eq!(next(Doing::Thinking, 12_300, Motion::Full), 700, "nothing was heard: only the seconds count");
        assert_eq!(next(Doing::Thinking, 1_100, Motion::Still), 8_900);
        assert_eq!(Zone::default().next(start, Motion::Full), None);
        let zone = Zone { work: Some(work(Doing::Thinking, start)), ..Zone::default() };
        assert_eq!(zone.next(start, Motion::Words), None);
    }

    #[test]
    fn reading_and_waiting_have_their_own_words() {
        let start = Instant::now();
        let row = |doing, columns| work(doing, start).line(at(start, 4_125), Motion::Full, columns).plain();
        let reading = Doing::Reading { done: 5_330, total: 13_000 };
        assert_eq!(row(reading.clone(), 80), "─●─ Reading  ━━━━────── 41% of 13k tokens · 4 s · Esc stops");
        assert_eq!(row(Doing::Waiting("Waiting for a free place, 2 in front".into()), 80), "○ Waiting for a free place, 2 in front · 4 s · Esc stops");
        assert_eq!(row(Doing::Steps(2), 80), "─●─ Running 2 steps · 4 s · Esc stops");
        assert_eq!(row(Doing::Step("Reading a file with a very long name in a deep folder.rs".into()), 50), "─●─ Reading a file with a very… · 4 s · Esc stops");
        for columns in [5, 12, 20, 40, 60, 80, 120, 200] {
            for doing in [reading.clone(), Doing::Thinking, Doing::Helpers, Doing::Reading { done: 1, total: 0 }] {
                assert!(work(doing, start).line(at(start, 4_000), Motion::Full, columns).width() < columns);
            }
        }
        assert_eq!(work(Doing::Thinking, start).sentence(), "Eva is thinking.");
        assert_eq!(work(Doing::Other("Sending…".into()), start).sentence(), "Sending.");
        assert_eq!(work(Doing::Step("Runs the tests".into()), start).sentence_with(Some("repair the total")), "Runs the tests. Next: repair the total.");
    }

    #[test]
    fn a_longer_step_names_what_comes_next_in_the_plan_when_there_is_room() {
        let start = Instant::now();
        let step = work(Doing::Step("Runs the tests".into()), start);
        let plan = [
            PlanItem { state: PlanState::Done, text: "Find the bug".into() },
            PlanItem { state: PlanState::Now, text: "Run the tests".into() },
            PlanItem { state: PlanState::Open, text: "repair the total".into() },
        ];
        assert_eq!(next_in_plan(&plan), Some("repair the total"));
        assert_eq!(step.line_with_next(at(start, 2_000), Motion::Full, 80, next_in_plan(&plan)).plain(), "●── Runs the tests · 2 s · Esc stops");
        assert_eq!(
            step.line_with_next(at(start, 84_000), Motion::Full, 80, next_in_plan(&plan)).plain(),
            "●── Runs the tests · 1 min 24 s · next repair the total · Esc stops"
        );
        assert_eq!(
            step.line_with(at(start, 23_000), Motion::Full, 80, next_in_plan(&plan), false).plain(),
            "●── Runs the tests · 23 s · next repair the total"
        );
        assert_eq!(
            step.line_with_next(at(start, 84_000), Motion::Still, 80, next_in_plan(&plan)).plain(),
            "● Runs the tests · 1 min 20 s · next repair the total · Esc stops"
        );
        // Narrow windows drop "next" first so the action, time, and stop key stay whole.
        assert_eq!(
            step.line_with_next(at(start, 84_000), Motion::Full, 50, next_in_plan(&plan)).plain(),
            "●── Runs the tests · 1 min 24 s · Esc stops"
        );
        let finished = [
            PlanItem { state: PlanState::Done, text: "Find the bug".into() },
            PlanItem { state: PlanState::Now, text: "Run the tests".into() },
        ];
        assert_eq!(next_in_plan(&finished), None);
    }

    #[test]
    fn only_a_controllable_queue_with_an_empty_prompt_shows_the_steering_key() {
        let now = Instant::now();
        let mut zone = busy(now);
        zone.waiting[0] = "a long queued message ".repeat(20);
        let rows = |zone: &Zone, empty, width| {
            zone.around_with(now, Motion::Still, width, 40, 1, false, empty)
                .above.into_iter().map(|line| line.plain()).collect::<Vec<_>>().join("\n")
        };
        assert!(!rows(&zone, true, 80).contains("Enter send after step"));
        zone.waiting_keys = true;
        assert!(!rows(&zone, false, 80).contains("Enter send after step"));
        assert_eq!(rows(&zone, true, 80).matches("Enter send after step · ↑ edit last").count(), 1);
        assert!(rows(&zone, true, 33).contains("Enter steer"));
        let small = zone.waiting_rows(56, 1, true);
        assert!(small[0].plain().contains("and 1 more   Enter send after step"));
        assert!(small[0].width() < 56);
    }

    fn busy(now: Instant) -> Zone {
        let item = |state, text: &str| PlanItem { state, text: text.into() };
        let helper = |name: &str, state, doing: &str| HelperRow { id: name.into(), name: name.into(), state, doing: doing.into(), ..HelperRow::default() };
        let status = Status { mode: "Ask for changes".into(), model: "Demo 32B".into(), context: Some(Fullness { percent: 44, about: false }), ..Status::default() };
        Zone {
            plan: vec![item(PlanState::Done, "Find why"), item(PlanState::Now, "Correct the old test"), item(PlanState::Open, "Run all tests")],
            helpers: vec![helper("Scout", StepState::Running, "reads docs/prices.md"), helper("Writer", StepState::Waiting, "waits for a free place")],
            side: vec![Line::from("  cargo clippy"), Line::from("  cargo test")],
            work: Some(work(Doing::Steps(2), now)),
            waiting: vec!["also look at the discount".into(), "and at the tax".into()],
            status: status.parts(),
            ..Zone::default()
        }
    }

    #[test]
    fn the_plan_shows_whole_as_one_row_or_not_at_all() {
        let now = Instant::now();
        let mut zone = busy(now);
        let mut plan = || {
            let above = zone.around(now, Motion::Still, 80, 50, 1).above;
            zone.next_plan();
            above.iter().take_while(|row| !row.plain().starts_with("Helpers")).count()
        };
        assert_eq!([plan(), plan(), plan(), plan()], [4, 1, 0, 4]);
    }

    #[test]
    fn a_low_window_keeps_what_matters() {
        let now = Instant::now();
        let zone = busy(now);
        let rows = |height, input| {
            let around = zone.around(now, Motion::Still, 80, height, input);
            let status = around.status.is_some();
            assert!(around.above.len() + usize::from(status) + input <= (height / 2).max(input + 1), "{height}");
            (around.above.iter().map(Line::plain).collect::<Vec<_>>(), status)
        };
        let (all, status) = rows(50, 1);
        assert!(status);
        let head = |left: &str| format!("{left}{}← open", " ".repeat(79 - crate::width(left) - crate::width("← open")));
        assert_eq!(all, [
            "Plan 1 of 3 done", "  ✓ Find why", "  ● Correct the old test", "  ○ Run all tests",
            &head("Helpers · 1 working · 1 waiting"), "○ Scout  reads docs/prices.md", "○ Writer waits for a free place",
            "  cargo clippy", "  cargo test",
            "● Running 2 steps · Esc stops",
            "  Then: also look at the discount   (after this work)", "  Then: and at the tax",
        ]);
        assert!(!rows(24, 1).0.iter().any(|row| row.contains("cargo")), "steps side by side go first");
        assert_eq!(rows(22, 1).0, [
            "Plan 1 of 3 done", "  ✓ Find why", "  ● Correct the old test", "  ○ Run all tests", &head("Helpers · 1 working · 1 waiting"),
            "● Running 2 steps · Esc stops",
            "  Then: also look at the discount   (after this work)", "  Then: and at the tax",
        ]);
        assert_eq!(rows(12, 1), (vec![
            "Plan 1 of 3 · now: Correct the old test".into(), head("Helpers · 1 working · 1 waiting"), "● Running 2 steps · Esc stops".into(),
            "  Then: also look at the discount and 1 more".into(),
        ], true));
        assert_eq!(rows(10, 1).1, false);
        assert_eq!(rows(4, 1).0, ["● Running 2 steps · Esc stops"]);
        assert_eq!(rows(10, 4).0, ["● Running 2 steps · Esc stops"], "a long message takes the room");
    }

    #[test]
    fn a_warning_in_the_status_line_goes_last() {
        let now = Instant::now();
        let all = Status { mode: "Allow everything".into(), all_allowed: true, model: "Demo 32B".into(), ..Status::default() };
        let zone = Zone { status: all.parts(), ..busy(now) };
        let around = zone.around(now, Motion::Still, 80, 6, 1);
        assert_eq!(around.status.unwrap().plain(), "Allow everything");
        assert_eq!(around.above.len(), 1);
    }


    #[test]
    fn crew_folds_to_head_row_when_fewer_than_six_conversation_lines_would_remain() {
        let now = Instant::now();
        let zone = Zone {
            helpers: vec![HelperRow { id: "h1".into(), name: "Rates".into(), state: StepState::Running, doing: "tracing".into(), ..HelperRow::default() }],
            work: Some(work(Doing::Helpers, now)),
            status: Status { mode: "Smart".into(), ..Status::default() }.parts(),
            ..Zone::default()
        };
        // Full live block = 2 helpers + 1 work + 1 status + 1 input = 5 rows.
        // At height 10 -> 5 history lines (< 6) -> only the head row of the crew shows.
        let low = zone.around(now, Motion::Still, 80, 10, 1);
        assert_eq!(low.above.iter().filter(|l| l.plain().starts_with("Helpers") || l.plain().starts_with('○')).count(), 1, "{low:?}");
        assert!(low.above[0].plain().starts_with("Helpers · 1 working"));
        // At height 11 -> 6 history lines (>= 6) -> head and helper row both show.
        let ok = zone.around(now, Motion::Still, 80, 11, 1);
        assert_eq!(ok.above.iter().filter(|l| l.plain().starts_with("Helpers") || l.plain().starts_with('○')).count(), 2, "{ok:?}");
    }

    #[test]
    fn no_row_is_as_wide_as_the_window() {
        let now = Instant::now();
        for columns in [1, 2, 10, 40, 60, 80, 120, 200] {
            for height in [2, 10, 24, 50] {
                let around = busy(now).around(now, Motion::Full, columns, height, 2);
                assert!(around.above.iter().chain(&around.status).all(|row| row.width() < columns.max(2)), "{columns}x{height}: {around:?}");
            }
        }
    }
}

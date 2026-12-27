//! Whole windows as text, at the widths people have: what stands there while Eva works, asks, and
//! waits for a yes.

use crate::panels::{HelperRow, PlanItem, PlanState, StepState};
use crate::status::{Fullness, Status};
use crate::testing::{key, Script, Term};
use crate::{Doing, Editor, Keys, Line, Paint, Role, Screen, Way, Work};
use std::time::{Duration, Instant};

type Window = Screen<Script, Vec<u8>>;

/// The window as it stands when nothing more is typed.
fn standing(columns: usize, height: usize, show: impl FnOnce(&mut Window)) -> Vec<String> {
    let mut screen = Screen::new(Script::new().sized(columns, height), Vec::new(), Paint::PLAIN, Editor::default());
    screen.invite("Write what comes next");
    let status = Status {
        mode: "Ask for changes".into(), model: "Demo 32B".into(), effort: "high".into(), speed: Some(74.2), cost: "free".into(),
        context: Some(Fullness { percent: 44, about: false }), folder: "demo-repo".into(), branch: "main".into(), ..Status::default()
    };
    screen.zone().status = status.parts();
    show(&mut screen);
    let mut term = Term::new(columns, height);
    term.feed(screen.live.out());
    let rows: Vec<String> = term.all().iter().map(|row| row.trim_end().to_string()).collect();
    assert!(rows.iter().all(|row| crate::width(row) < columns), "{rows:#?}");
    let end = rows.iter().rposition(|row| !row.is_empty()).map_or(0, |at| at + 1);
    rows[..end].to_vec()
}

const LAST: [(usize, &str); 3] = [
    (60, "Ask for changes · Demo 32B · 44% used · demo-repo main"),
    (80, "Ask for changes · Demo 32B · high · 44% used · 74 tok/s · free · demo-repo main"),
    (120, "Ask for changes · Demo 32B · high · 44% used · 74 tok/s · free · demo-repo main"),
];

fn at_work(screen: &mut Window) {
    let now = Keys::now(&screen.keys);
    let item = |state, text: &str| PlanItem { state, text: text.into() };
    let helper = |name: &str, state, doing: &str, seconds| HelperRow { id: name.into(), name: name.into(), state, doing: doing.into(), time: Some(Duration::from_secs(seconds)), ..HelperRow::default() };
    let zone = screen.zone();
    zone.plan = vec![
        item(PlanState::Done, "Find why the total is wrong"),
        item(PlanState::Done, "Repair the sum"),
        item(PlanState::Now, "Correct the old test"),
        item(PlanState::Open, "Run all tests"),
    ];
    zone.helpers = vec![helper("Scout", StepState::Running, "reads docs/prices.md", 41), helper("Writer", StepState::Waiting, "waits for a free place", 0)];
    zone.waiting = vec!["also look at the discount".into()];
    let since = now.checked_sub(Duration::from_secs(48)).unwrap_or_else(Instant::now);
    screen.work(Some(Work { doing: Doing::Step("Changing tests/cart.rs".into()), since, heard: now, stop: "Esc stops" }));
    screen.print("✓ Changed src/sum.rs +3 −1\n").unwrap();
}

#[test]
fn eva_at_work_with_a_plan_and_helpers() {
    for (columns, last) in LAST {
        let work_row = if columns == 60 {
            "●── Changing tests/cart.rs · 48 s · Esc stops"
        } else {
            "●── Changing tests/cart.rs · 48 s · next Run all tests · Esc stops"
        };
        let w = (columns - 1).min(120);
        let head = |left: &str| format!("{left}{}← open", " ".repeat(w - crate::width(left) - crate::width("← open")));
        let scout = format!("○ Scout  reads docs/prices.md{}41 s", " ".repeat(w - crate::width("○ Scout  reads docs/prices.md") - 4));
        assert_eq!(standing(columns, 30, at_work), [
            "✓ Changed src/sum.rs +3 −1",
            "Plan 2 of 4 done",
            "  ✓ Find why the total is wrong",
            "  ✓ Repair the sum",
            "  ● Correct the old test",
            "  ○ Run all tests",
            &head("Helpers · 1 working · 1 waiting"),
            &scout,
            "○ Writer waits for a free place",
            work_row,
            "  Then: also look at the discount   (after this work)",
            "› Write what comes next",
            last,
        ], "{columns}");
        // A low window keeps what matters.
        assert_eq!(standing(columns, 12, at_work), [
            "✓ Changed src/sum.rs +3 −1",
            "Plan 2 of 4 · now: Correct the old test",
            &head("Helpers · 1 working · 1 waiting"),
            work_row,
            "  Then: also look at the discount   (after this work)",
            "› Write what comes next",
            last,
        ], "{columns}");
    }
}

#[test]
fn a_question_with_its_choices() {
    for (columns, last) in LAST {
        let rows = standing(columns, 24, |screen| {
            screen.print("I found two ways to keep the prices.\n\n").unwrap();
            let way = |number, label: &str, detail: &str| Way { key: number, number: Some(number), letter: false, label: label.into(), detail: detail.into() };
            let ways = [
                way('1', "A temporary folder", "Eva would take this. Nothing stays behind."),
                way('2', "The database on this computer", ""),
                way('3', "Something else, in my own words", ""),
            ];
            let foot = "Up, Down: choose · Enter: take it · Esc: no answer";
            assert!(screen.choose_way("Where should the tests keep their data? (1 of 2)", &ways, None, foot).is_err());
        });
        // What does not fit in the row goes on below it: nothing of a choice is cut.
        let first: &[&str] = match columns {
            60 => &["› 1  A temporary folder  Eva would take this. Nothing stays", "     behind."],
            _ => &["› 1  A temporary folder  Eva would take this. Nothing stays behind."],
        };
        let above = ["I found two ways to keep the prices.", "", "? Where should the tests keep their data? (1 of 2)"];
        let below = ["  2  The database on this computer", "  3  Something else, in my own words", "  Up, Down: choose · Enter: take it · Esc: no answer", last];
        assert_eq!(rows, [&above, first, &below].concat(), "{columns}");
    }
}

#[test]
fn a_step_that_needs_a_yes() {
    for (columns, last) in LAST {
        let rows = standing(columns, 24, |screen| {
            screen.print("? Eva wants to run a command in ~/demo-repo\n\n     git push origin repair-the-sum\n\n").unwrap();
            let way = |key, number, letter, label: &str| Way { key, number: Some(number), letter, label: label.into(), detail: String::new() };
            let ways = [
                way('y', '1', true, "Yes, once"), way('a', '2', true, "Yes, and from now on in this chat: git commands"),
                way('n', '3', true, "No"), way('i', '4', false, "No, and tell Eva what to do instead"),
            ];
            let foot = || Line::new().with(Role::Dim, "Waits until 14:32 · Ctrl+C stops the work");
            assert!(screen.decide(&ways, &foot, &mut || None).is_err());
        });
        assert_eq!(rows, [
            "? Eva wants to run a command in ~/demo-repo",
            "",
            "     git push origin repair-the-sum",
            "",
            "  1 or y  Yes, once",
            "  2 or a  Yes, and from now on in this chat: git commands",
            "  3 or n  No",
            "  4       No, and tell Eva what to do instead",
            "  Waits until 14:32 · Ctrl+C stops the work",
            last,
        ], "{columns}");
    }
}

#[test]
fn a_message_that_is_typed_while_eva_works() {
    for (columns, last) in LAST {
        let rows = standing(columns, 24, |screen| {
            screen.keys = "and the tax".chars().fold(Script::new().sized(columns, 24), |script, c| script.after(20, key(c)));
            let now = Keys::now(&screen.keys);
            screen.work(Some(Work { doing: Doing::Reading { done: 5_330, total: 13_000 }, since: now, heard: now, stop: "Esc stops" }));
            while screen.poll(Duration::from_millis(100), true).unwrap().is_none() && screen.editor().text() != "and the tax" {}
        });
        assert_eq!(rows[rows.len() - 3..], ["─●─ Reading  ━━━━────── 41% of 13k tokens · Esc stops", "› and the tax", last], "{columns}");
    }
}

#[test]
fn design_sheet_footer_working_row_and_turn_end_at_80_and_120() {
    use crate::panels::{end_row, End, TurnEnd};
    use crate::{Command, Depth, Motion, Signs, Theme};
    use std::sync::LazyLock;

    static DARK: LazyLock<Theme> = LazyLock::new(|| Theme::fitting(Some(true)));
    static LIGHT: LazyLock<Theme> = LazyLock::new(|| Theme::fitting(Some(false)));
    let (dark, light) = (&*DARK, &*LIGHT);

    let sheet_status = Status {
        mode: "Smart".into(),
        model: "Demo 32B".into(),
        effort: "medium".into(),
        context: Some(Fullness { percent: 18, about: false }),
        tokens: Some((18_000, 2_000)),
        folder: "demo-shop".into(),
        branch: "main".into(),
        title: "Speed up checkout".into(),
        ..Status::default()
    };

    for (columns, want_footer) in [
        (120, "Smart · Demo 32B · medium · 18% used · 18k in 2k out · demo-shop main                                 Speed up checkout"),
        (80,  "Smart · Demo 32B · medium · 18% used · demo-shop main         Speed up checkout"),
    ] {
        // Working row omits duplicate "Esc stops" when the empty input hint already says it.
        let mut screen = Screen::new(Script::new().sized(columns, 24), Vec::new(), Paint::PLAIN, Editor::new(Vec::new(), &[Command::new("model", "Choose the model")]));
        screen.invite("Esc stops · Enter queues");
        screen.zone().status = sheet_status.parts();
        screen.zone().plan = vec![
            PlanItem { state: PlanState::Now, text: "Timing checkout".into() },
            PlanItem { state: PlanState::Open, text: "compare results".into() },
        ];
        let now = Keys::now(&screen.keys);
        let since = now.checked_sub(Duration::from_secs(23)).unwrap_or_else(Instant::now);
        screen.work(Some(Work { doing: Doing::Step("Timing checkout".into()), since, heard: now, stop: "Esc stops" }));
        screen.frame().unwrap();
        let mut term = Term::new(columns, 24);
        term.feed(screen.live.out());
        let rows: Vec<String> = term.all().iter().map(|r| r.trim_end().to_string()).filter(|r| !r.is_empty()).collect();
        assert_eq!(rows[rows.len() - 3..], [
            "●── Timing checkout · 23 s · next compare results",
            "› Esc stops · Enter queues",
            want_footer,
        ], "{columns}");

        // Typing hides the empty-input hint, so "Esc stops" returns to the working row.
        screen.editor().set("check tax");
        screen.draw().unwrap();
        let mut term = Term::new(columns, 24);
        term.feed(screen.live.out());
        let rows: Vec<String> = term.all().iter().map(|r| r.trim_end().to_string()).filter(|r| !r.is_empty()).collect();
        assert!(rows.iter().any(|r| r.contains("Timing checkout") && r.contains("Esc stops")), "{rows:#?}");

        // Footer stays as the last line even when the "/" menu is open.
        screen.work(None);
        screen.editor().set("/");
        screen.draw().unwrap();
        let mut term = Term::new(columns, 24);
        term.feed(screen.live.out());
        let rows: Vec<String> = term.all().iter().map(|r| r.trim_end().to_string()).filter(|r| !r.is_empty()).collect();
        assert_eq!(rows.last().map(String::as_str), Some(want_footer), "{rows:#?}");

        // Without an input line (`eva run`), "Esc stops" always stays on the working row.
        let mut run = Screen::new(Script::new().sized(columns, 24), Vec::new(), Paint::PLAIN, Editor::default()).without_input();
        run.zone().status = sheet_status.parts();
        let rnow = Keys::now(&run.keys);
        let rsince = rnow.checked_sub(Duration::from_secs(23)).unwrap_or_else(Instant::now);
        run.work(Some(Work { doing: Doing::Step("Timing checkout".into()), since: rsince, heard: rnow, stop: "Esc stops" }));
        run.frame().unwrap();
        let mut term = Term::new(columns, 24);
        term.feed(run.live.out());
        let rows: Vec<String> = term.all().iter().map(|r| r.trim_end().to_string()).filter(|r| !r.is_empty()).collect();
        assert_eq!(rows, [
            "●── Timing checkout · 23 s · Esc stops",
            want_footer,
        ], "{columns}");
    }

    // Dark, light, NO_COLOR and ASCII signs all render the footer, working row and turn end cleanly.
    let done = end_row(&TurnEnd { end: End::Done, time: Duration::from_secs(66), steps: 20, at: "14:38".into(), ..TurnEnd::default() }, 80);
    let footer = crate::fit(&sheet_status.parts(), 80);
    let now = Instant::now();
    let work = Work { doing: Doing::Step("Timing checkout".into()), since: now, heard: now, stop: "Esc stops" }
        .line_with(now + Duration::from_secs(23), Motion::Still, 80, Some("compare results"), false);
    for paint in [
        Paint::new(dark, Depth::True, Signs::Full),
        Paint::new(light, Depth::True, Signs::Full),
        Paint::new(dark, Depth::None, Signs::Full),
        Paint::new(dark, Depth::None, Signs::Ascii),
    ] {
        for line in [&done, &footer, &work] {
            let out = line.paint(paint);
            if paint.depth() == Depth::None {
                assert!(!out.contains("38;"), "NO_COLOR must not emit colour escapes: {out:?}");
            }
            if paint.signs() == Signs::Ascii {
                assert!(out.is_ascii(), "ASCII signs must stay ASCII: {out:?}");
            }
        }
    }
}

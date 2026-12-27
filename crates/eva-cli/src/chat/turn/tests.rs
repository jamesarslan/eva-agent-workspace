//! What stands on the screen after a turn and in the middle of one, as text.

use super::super::details::{changed, Detail};
use super::*;
use crate::harness_cmd::ALLOW_ONCE;
use chrono::TimeDelta;
use eva_harness::kept::KeptRow;
use eva_tui::testing::{ctrl, key, press, Reader, Term};
use eva_tui::{Event, KeyCode};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

type Typed = Vec<(&'static str, Vec<Event>)>;

/// Watch a turn with these events in a window of this size. Returns everything that stands in the
/// window and above it, and all bytes.
fn turn(size: (usize, usize), facts: &mut Facts, typed: Typed, tell: impl FnOnce(&Sender<TurnEvent>)) -> (Vec<String>, String) {
    let (send, events) = channel();
    tell(&send);
    let (mut screen, paper) = Reader::sit(size, typed);
    watch(&mut screen, &events, false, facts, &mut || {}).unwrap();
    screen.close().unwrap();
    let mut term = Term::new(size.0, size.1);
    term.feed(paper.text().as_bytes());
    let rows: Vec<String> = term.all().iter().map(|row| row.trim_end().to_string()).collect();
    assert!(rows.iter().all(|row| eva_tui::width(row) < size.0), "{rows:?}");
    (rows, paper.text())
}

fn over(kind: StepKind, label: &str) -> Step {
    Step { kind, ..Step::said(label, StepState::Done, label) }
}

#[test]
fn a_queued_status_from_before_ask_cannot_restore_the_full_access_label() {
    struct Revoked;
    impl<K: Keys, W: Write> Worker<K, W> for Revoked {
        fn stop(&mut self) {}
        fn allowed(&mut self) -> Option<Allowed> {
            Some(Allowed::kinds(false, false))
        }
    }
    let (send, events) = channel();
    send.send(TurnEvent::Asking(Allowed { words: "Full access".into(), all: true })).unwrap();
    send.send(TurnEvent::Done(None)).unwrap();
    let (mut screen, _) = Reader::sit((80, 24), vec![]);
    let mut facts = Facts::default();
    watch(&mut screen, &events, false, &mut facts, &mut Revoked).unwrap();
    assert_eq!(facts.allowed, Allowed::kinds(false, false));
}

fn row(sign: char, line: u32, text: &str) -> KeptRow {
    KeptRow { sign, line, text: text.into() }
}

/// Facts that know the lines of one change, `src/sum.rs`.
fn known() -> Facts {
    let mut facts = Facts::default();
    facts.look_in("demo", || Details::new(|id| match id {
        "Changed src/sum.rs" => Ok(Detail {
            rows: vec![row(' ', 12, "pub fn total(items: &[Item]) -> u64 {"), row('-', 13, "    old(items)"), row('+', 13, "    new(items)"), row(' ', 14, "}")],
            ..Detail::default()
        }),
        "Changed tests/cart.rs" => Ok(Detail { rows: (1..=40).map(|n| row('+', n, "line")).collect(), ..Detail::default() }),
        _ => Err("not there".into()),
    }));
    facts
}

fn approval(detail: &str, reply: impl Fn(Decision) -> Result<(), String> + Send + 'static) -> Approval {
    Approval {
        title: "Eva wants to run a command in ~/demo-repo".into(),
        detail: detail.into(),
        change: None,
        cut: false,
        why: "It changes the copy on the server, which others use.".into(),
        yes: ALLOW_ONCE.into(),
        no: None,
        always: None,
        tool: false,
        everything: None,
        until: None,
        local: None,
        gone: Box::new(|| None),
        reply: Box::new(reply),
    }
}

/// Answers with the decision, and ends the turn.
fn ends(send: &Sender<TurnEvent>, said: &Arc<Mutex<Vec<Decision>>>) -> impl Fn(Decision) -> Result<(), String> + Send + 'static {
    let (send, said) = (send.clone(), Arc::clone(said));
    move |decision| {
        said.lock().unwrap().push(decision);
        let _ = send.send(TurnEvent::Done(None));
        Ok(())
    }
}

#[test]
fn the_steps_of_a_turn_stay_as_calm_rows() {
    let events = |send: &Sender<TurnEvent>| {
        let steps = [
            Step { time: Some(Duration::from_millis(400)), ..over(StepKind::Read, "Read src/cart.rs") },
            Step { time: Some(Duration::from_millis(400)), ..over(StepKind::Read, "Read src/sum.rs") },
            Step { time: Some(Duration::from_millis(400)), ..over(StepKind::Read, "Read tests/cart.rs") },
            Step { path: Some("src/sum.rs".into()), added: 1, removed: 1, ..over(StepKind::Change, "Changed src/sum.rs") },
            Step { path: Some("tests/cart.rs".into()), added: 38, removed: 2, ..over(StepKind::Change, "Changed tests/cart.rs") },
            Step { state: StepState::Failed, time: Some(Duration::from_secs(12)), note: "ended with 101".into(), ..over(StepKind::Run, "Ran cargo test") },
            Step { state: StepState::Refused, note: "you said no".into(), ..over(StepKind::Run, "Not done: git push origin main") },
        ];
        for step in steps {
            send.send(TurnEvent::Step(Step { state: StepState::Running, ..step.clone() })).unwrap();
            send.send(TurnEvent::Step(step)).unwrap();
        }
        send.send(TurnEvent::Text("One test still expects the old sum.".into())).unwrap();
        send.send(TurnEvent::Done(None)).unwrap();
    };
    let (rows, _) = turn((80, 24), &mut known(), Vec::new(), events);
    assert_eq!(rows[..13], [
        "✓ Read src/cart.rs, src/sum.rs and tests/cart.rs · 1 s",
        "✓ Changed src/sum.rs +1 −1",
        "   12   pub fn total(items: &[Item]) -> u64 {",
        "   13 −     old(items)",
        "   13 +     new(items)",
        "   14   }",
        "✓ Changed tests/cart.rs +38 −2 · Ctrl+O shows it",
        "× Ran cargo test · 12 s · exit 101 · Ctrl+O shows it",
        "– Not done: git push origin main · you said no",
        "",
        "One test still expects the old sum.",
        "",
        rows[12].as_str(),
    ]);
    // What was refused is no step that was done.
    assert!(rows[12].starts_with("▪ Done · 6 steps · 2 files +39 −3"), "{}", rows[12]);
    for columns in [60, 120, 200] {
        let (other, _) = turn((columns, 24), &mut known(), Vec::new(), events);
        assert_eq!(other[..12], rows[..12], "{columns}");
    }
}

#[test]
fn the_last_row_counts_the_files_that_a_command_made() {
    let done = Tally { steps: 2, files: ["src/sum.rs".to_string()].into(), added: 1, removed: 1 };
    let change = |total| Some((eva_harness::LastChange { total, added: 5, removed: 1, ..Default::default() }, "not checked".to_string()));
    assert_eq!(done.with(change(3)), (3, 5, 1, "not checked".into()));
    assert_eq!(done.with(None), (1, 1, 1, String::new()));
    // Not all of it was kept, so the steps know more.
    assert_eq!(done.with(change(0)), (1, 1, 1, "not checked".into()));
    assert_eq!(Tally::default().with(change(1)), (1, 5, 1, "not checked".into()));
}

#[test]
fn a_long_command_never_hides_how_it_ended() {
    for (columns, hint) in [(59, false), (60, false), (80, true), (120, true)] {
        let (rows, _) = turn((columns, 24), &mut known(), Vec::new(), |send| {
            let step = over(StepKind::Run, "Ran echo running 14 tests; sleep 2; cargo test --workspace --locked");
            send.send(TurnEvent::Step(Step { state: StepState::Failed, time: Some(Duration::from_secs(2)), note: "ended with 101".into(), ..step })).unwrap();
            send.send(TurnEvent::Done(None)).unwrap();
        });
        assert!(rows[0].starts_with("× Ran echo running") && rows[0].contains(" · 2 s · exit 101"), "{rows:?}");
        assert_eq!(rows[0].ends_with(" · Ctrl+O shows it"), hint, "{rows:?}");
    }
}

#[test]
fn two_hundred_steps_take_few_rows_and_are_all_counted() {
    let (rows, _) = turn((80, 24), &mut Facts::default(), Vec::new(), |send| {
        for n in 0..200 {
            send.send(TurnEvent::Step(over(StepKind::Read, &format!("Read src/part_{n}.rs")))).unwrap();
        }
        send.send(TurnEvent::Done(None)).unwrap();
    });
    assert!(rows.len() < 8 && rows[0].starts_with("✓ Read src/part_0.rs, src/part_1.rs"), "{rows:?}");
    assert!(rows[2].contains(" more"), "{rows:?}");
    assert!(rows.iter().any(|row| row.starts_with("▪ Done · 200 steps")), "{rows:?}");
}

#[test]
fn an_answer_that_breaks_twice_says_so_and_comes_whole() {
    let (rows, _) = turn((80, 24), &mut Facts::default(), Vec::new(), |send| {
        for attempt in [2, 3] {
            send.send(TurnEvent::Text("The sum leaves out the cou".into())).unwrap();
            send.send(TurnEvent::Again { why: "The connection broke.".into(), attempt, of: 5 }).unwrap();
        }
        send.send(TurnEvent::Text("The sum leaves out the count.".into())).unwrap();
        send.send(TurnEvent::Done(None)).unwrap();
    });
    let text = rows.join("\n");
    assert!(text.contains("The connection broke. Eva starts this answer again, try 2 of 5."), "{text}");
    assert!(text.contains("try 3 of 5.") && text.trim_end().ends_with("The sum leaves out the count."), "{text}");
}

#[test]
fn a_plan_is_printed_once_and_only_when_a_part_is_left() {
    let item = |id: &str, status| TodoItem { id: id.into(), title: format!("Part {id}"), status };
    let shown = |last| {
        let (rows, _) = turn((80, 24), &mut Facts::default(), Vec::new(), |send| {
            for status in [TodoStatus::Pending, TodoStatus::InProgress, last] {
                send.send(TurnEvent::Todo(vec![item("1", TodoStatus::Done), item("2", status)])).unwrap();
                send.send(TurnEvent::Step(over(StepKind::named("own"), "Checklist updated"))).unwrap();
                send.send(TurnEvent::Step(over(StepKind::Run, "Ran cargo test"))).unwrap();
            }
            send.send(TurnEvent::Done(None)).unwrap();
        });
        rows.join("\n")
    };
    let left = shown(TodoStatus::InProgress);
    assert_eq!(left.matches("Plan 1 of 2 done\n  ✓ Part 1\n  ● Part 2").count(), 1, "{left}");
    let all = shown(TodoStatus::Done);
    assert!(!all.contains("Part 1") && !all.contains("Checklist") && all.contains("plan 2 of 2"), "{all}");
}

#[test]
fn a_step_is_seen_to_its_last_line_before_a_yes_and_earlier_keys_answer_nothing() {
    let long = (1..=40).map(|n| format!("echo line_{n}")).collect::<Vec<_>>().join("\n");
    for columns in [60, 80, 120] {
        let said = Arc::new(Mutex::new(Vec::new()));
        let early = vec![key('1'), key('y'), press(KeyCode::Down), press(KeyCode::Enter), key('4')];
        let (rows, bytes) = turn(
            (columns, 16),
            &mut Facts::default(),
            vec![
                ("", early),
                ("32 more lines · y or Ctrl+O shows all first", vec![ctrl('o')]),
                ("echo line_40", Vec::new()),
                ("n No", vec![key('3')]),
            ],
            |send| {
                send.send(TurnEvent::Approval(approval(&long, ends(send, &said)))).unwrap();
            },
        );
        assert_eq!(*said.lock().unwrap(), [Decision::No]);
        let (before_expand, after_expand) = bytes.split_once("32 more lines · y or Ctrl+O shows all first").unwrap();
        assert!((1..=8).all(|n| before_expand.contains(&format!("echo line_{n}"))), "first 8 rows shown before Ctrl+O");
        assert!(!before_expand.contains("echo line_40"), "long command stays capped before Ctrl+O");
        assert!((9..=40).all(|n| after_expand.contains(&format!("echo line_{n}"))), "Ctrl+O shows every line to the last");
        assert!(bytes.contains("? Eva wants to run a command in ~/demo-repo"), "{bytes}");
        assert!(bytes.contains("It changes the copy on the server, which others use."), "{bytes}");
        let text = rows.join("\n");
        assert!(!text.contains("Not allowed"), "refusal leaves no extra Not allowed row: {text}");
    }
}

#[test]
fn a_number_always_means_the_same() {
    // A letter can be the first one of a message, so it only chooses its row and Enter takes it.
    let enter = || press(KeyCode::Enter);
    for (keys, always, decision, words) in [
        (vec![key('1')], true, Decision::Once, "Allowed once"),
        (vec![key('2')], true, Decision::Always, "Always in this chat: git commands"),
        (vec![key('a'), enter()], true, Decision::Always, "Always in this chat"),
        (vec![key('3')], false, Decision::No, ""),
    ] {
        let shown = format!("{keys:?}");
        let said = Arc::new(Mutex::new(Vec::new()));
        let (rows, _) = turn((80, 24), &mut Facts::default(), vec![("n No", keys)], |send| {
            let always = always.then(|| "git commands".to_string());
            send.send(TurnEvent::Approval(Approval { always, ..approval("git push", ends(send, &said)) })).unwrap();
        });
        assert_eq!(*said.lock().unwrap(), [decision], "{shown}");
        if words.is_empty() {
            assert!(!rows.join("\n").contains("Not allowed"), "{rows:?}");
        } else {
            assert!(rows.join("\n").contains(words), "{rows:?}");
        }
    }
    // The second answer is not offered, so its number does nothing.
    let said = Arc::new(Mutex::new(Vec::new()));
    let typed = vec![("n No", vec![key('2')]), ("", vec![key('n'), enter()])];
    turn((80, 24), &mut Facts::default(), typed, |send| send.send(TurnEvent::Approval(approval("git push", ends(send, &said)))).unwrap());
    assert_eq!(*said.lock().unwrap(), [Decision::No]);
}

#[test]
fn the_question_about_a_folder_has_its_own_answers_and_ctrl_c_keeps_nothing() {
    for (typed, decision, words) in [
        (vec![key('1')], Decision::Once, "Yes, they may run"),
        (vec![key('3')], Decision::No, "Work without them"),
        (vec![key('4')], Decision::Later, "Not now. Nothing was kept"),
        (vec![ctrl('c')], Decision::Later, "Nothing was kept. Stopping"),
    ] {
        let said = Arc::new(Mutex::new(Vec::new()));
        let (rows, _) = turn((80, 24), &mut Facts::default(), vec![("Not now", typed)], |send| {
            let ask = Approval { yes: eva_trust::YES.into(), no: Some(eva_trust::NO.into()), ..approval("This folder brings a hook.", ends(send, &said)) };
            send.send(TurnEvent::Approval(ask)).unwrap();
        });
        assert_eq!(*said.lock().unwrap(), [decision]);
        let rows = rows.join("\n");
        assert!(rows.contains(words) && !rows.contains("Tell Eva"), "{rows}");
    }
}

#[test]
fn a_change_that_wants_a_yes_hides_no_sign_and_no_end_of_a_line() {
    let said = Arc::new(Mutex::new(Vec::new()));
    // It would delete the row, look like nothing, and go on behind the edge of the window.
    let line = format!("run(\"safe\"); \u{1b}[2K\u{200b}{} rm_all()", "z".repeat(70));
    let (rows, bytes) = turn((60, 10), &mut known(), vec![("n No", vec![key('1')])], |send| {
        let change = WholeChange { file: "src/sum.rs".into(), rows: changed(vec![row(' ', 9, "before"), row('+', 10, &line)]) };
        let step = approval("write src/sum.rs", ends(send, &said));
        send.send(TurnEvent::Approval(Approval { title: "Eva wants to change a file".into(), change: Some(change), ..step })).unwrap();
    });
    assert_eq!(*said.lock().unwrap(), [Decision::Once]);
    assert!(!bytes.contains("\u{1b}[2K\u{200b}") && !bytes.contains('\u{200b}'), "nothing hidden goes to the terminal");
    let text = rows.join("\n");
    assert!(text.contains("src/sum.rs\n 9   before\n10 + run("), "{text}");
    assert_eq!(text.matches('z').count(), 70, "{text}");
    assert!(text.contains("rm_all()") && !text.contains('…'), "{text}");
}

#[test]
fn a_question_without_an_answer_ends_with_its_time() {
    let left = |seconds: i64, words: &'static str| {
        let asked = Arc::new(Mutex::new(0));
        let said = Arc::new(Mutex::new(Vec::new()));
        let (rows, bytes) = turn((80, 24), &mut Facts::default(), vec![(words, Vec::new())], |send| {
            let (end, asked) = (send.clone(), Arc::clone(&asked));
            let gone = Box::new(move || {
                *asked.lock().unwrap() += 1;
                (*asked.lock().unwrap() > 3).then(|| {
                    let _ = end.send(TurnEvent::Done(None));
                    "Nobody answered until 14:32, so Eva did not do it. Say \"go on\" and she asks again.".to_string()
                })
            });
            let until = Some(Local::now() + TimeDelta::seconds(seconds));
            send.send(TurnEvent::Approval(Approval { until, gone, ..approval("git push", ends(send, &said)) })).unwrap();
        });
        assert!(said.lock().unwrap().is_empty());
        assert!(rows.join("\n").contains("Nobody answered until 14:32, so Eva did not do it."), "{rows:?}");
        assert!(bytes.contains(words), "{bytes}");
    };
    left(600, "Waits until ");
    left(10, "Less than 30 seconds left");
}

#[test]
fn the_window_of_the_steps_makes_room_for_a_question() {
    let said = Arc::new(Mutex::new(Vec::new()));
    let typed = vec![("Ran cargo test", vec![ctrl('o')]), ("Steps  1 of 1", Vec::new()), ("Allow once", vec![key('1')])];
    let (rows, bytes) = turn((80, 24), &mut known(), typed, |send| {
        send.send(TurnEvent::Step(over(StepKind::Run, "Ran cargo test"))).unwrap();
        let (send, said) = (send.clone(), Arc::clone(&said));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            send.send(TurnEvent::Text("Now the push.".into())).unwrap();
            let step = approval("git push", ends(&send, &said));
            send.send(TurnEvent::Approval(step)).unwrap();
        });
    });
    assert_eq!(*said.lock().unwrap(), [Decision::Once]);
    assert!(bytes.contains("\x1b[?1049h") && bytes.contains("\x1b[?1049l"));
    assert!(bytes.find("Now the push.").unwrap() < bytes.find("? Eva wants").unwrap(), "{bytes}");
    assert!(rows.join("\n").contains("Allowed once"), "{rows:?}");
}

#[test]
fn an_error_is_short_and_a_second_one_is_counted() {
    let mut facts = Facts::default();
    let mut fail = || turn((80, 24), &mut facts, Vec::new(), |send| {
        send.send(TurnEvent::Done(Some("The model did not answer.\nIts server on this computer is not running.".into()))).unwrap();
    }).0;
    let first = fail();
    assert_eq!(first[..2], ["× The model did not answer.", "  Its server on this computer is not running."]);
    assert_eq!(first.len(), 2, "{first:?}");
    assert!(fail().contains(&"  The same again, 2 times now.".to_string()));
    assert!(!fail().join("\n").contains("The same again"));
}

#[test]
fn reading_progress_does_not_overwrite_a_running_step() {
    let (send, events) = channel();
    send.send(TurnEvent::Step(Step { kind: StepKind::Run, ..Step::said("s1", StepState::Running, "Running sleep 9") })).unwrap();
    send.send(TurnEvent::Gauges(Box::new(Gauges {
        reading: Some(eva_turns::gauges::Reading { done: 0, total: 3_400 }),
        ..Gauges::default()
    }))).unwrap();
    let (mut screen, paper) = Reader::sit((80, 24), vec![("Running sleep 9", Vec::new())]);
    let end = send.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        let _ = end.send(TurnEvent::Step(over(StepKind::Run, "Ran sleep 9")));
        let _ = end.send(TurnEvent::Done(None));
    });
    watch(&mut screen, &events, false, &mut Facts::default(), &mut || {}).unwrap();
    screen.close().unwrap();
    let bytes = paper.text();
    assert!(bytes.contains("Running sleep 9"), "{bytes}");
    assert!(!bytes.contains("Reading  ") && !bytes.contains("3.4k tokens"), "side reading overwrote work line:\n{bytes}");
}

#[cfg(feature = "full")]
#[test]
fn pre_queued_messages_stay_visible_while_the_steered_answer_runs() {
    let (send, events) = channel();
    let (mut screen, paper) = Reader::sit((80, 24), vec![("Then: second", Vec::new())]);
    let end = send.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        let _ = end.send(TurnEvent::Text("Steered reply.".into()));
        let _ = end.send(TurnEvent::Done(None));
    });
    let mut stop = |_| {};
    let spot = super::super::commands::shared::Spot {
        surface: super::super::commands::Surface::Local,
        eva: None,
        of: super::super::commands::eva::Of::Nothing,
        session: None,
        folder: None,
        asks: super::super::commands::shared::Asks::Nobody,
        modes: super::super::commands::shared::Modes::None(""),
        gauges: Gauges::default(),
        plan: Vec::new(),
        page: String::new(),
        history: eva_tui::History::for_folder(&std::env::temp_dir(), "eva-steer-test"),
    };
    let input = super::super::local::InTurn::default();
    let mut worker = super::super::working::Answering { steering: Some(&input), stop: &mut stop, spot, ask: None, waiting: vec!["second".into(), "third".into()], handoff_blocker: None };
    let watched = watch(&mut screen, &events, false, &mut Facts::default(), &mut worker).unwrap();
    screen.close().unwrap();
    let bytes = paper.text();
    assert!(bytes.contains("Then: second") && bytes.contains("Then: third"), "{bytes}");
    assert!(bytes.contains("Enter send after step"), "{bytes}");
    assert_eq!(watched.waiting.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["second", "third"]);
}

fn steering_spot(dir: &std::path::Path, send: Sender<TurnEvent>) -> super::super::commands::shared::Spot {
    use super::super::commands::{shared::{Asks, Modes, Spot}, Surface};
    let asking = Arc::new(crate::asking_off::LocalAsking::new(dir.into(), send, (false, false)));
    Spot {
        surface: Surface::Local,
        #[cfg(feature = "full")]
        eva: None,
        #[cfg(feature = "full")]
        of: super::super::commands::eva::Of::Nothing,
        folder: Some(dir.into()),
        asks: Asks::Local(Arc::clone(&asking)),
        modes: Modes::Local(asking),
        gauges: Gauges::default(),
        plan: Vec::new(),
        session: None,
        #[cfg(feature = "full")]
        page: String::new(),
        #[cfg(feature = "full")]
        history: eva_tui::History::for_folder(dir, "demo"),
    }
}

#[test]
fn steering_with_empty_enter_sends_only_the_first_message_and_never_asks_for_a_stop() {
    use super::super::{local::InTurn, working::{Answering, Steering}};
    let dir = tempfile::tempdir().unwrap();
    let (send, events) = channel();
    let (mut screen, paper) = Reader::sit((80, 24), vec![("Then: first", vec![press(KeyCode::Enter)])]);
    let spot = steering_spot(dir.path(), send.clone());
    let input = &InTurn::default();
    let mut worker = Answering {
        steering: Some(input), stop: &mut |_| panic!("steering must leave the step running"), spot, ask: None,
        waiting: vec!["first".into(), "second".into()], handoff_blocker: None,
    };
    let mut session = eva_harness::Session::create(dir.path(), "demo").unwrap();
    let watched = std::thread::scope(|scope| {
        scope.spawn(|| {
            let start = Instant::now();
            while input.ready() && start.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let cancel = eva_harness::Cancel::new();
            if let Some(message) = input.deliver(&mut session, &cancel, 4096).unwrap() {
                send.send(TurnEvent::Step(over(StepKind::Run, "Ran a check"))).unwrap();
                send.send(TurnEvent::Steered(message)).unwrap();
                send.send(TurnEvent::Text("Revised answer.".into())).unwrap();
            }
            send.send(TurnEvent::Done(None)).unwrap();
        });
        watch(&mut screen, &events, false, &mut Facts::default(), &mut worker).unwrap()
    });
    screen.close().unwrap();
    assert_eq!(session.asked().collect::<Vec<_>>(), [(1, "first")]);
    assert_eq!(watched.waiting, [Message::from("second")]);
    let bytes = paper.text();
    assert!(bytes.contains("Ran a check") && bytes.contains("Revised answer."), "{bytes}");
    assert!(!bytes.contains("Stopping") && !bytes.contains("Stopped"), "{bytes}");
}

#[test]
fn steering_that_loses_the_race_with_completion_or_escape_keeps_the_message() {
    use super::super::{local::InTurn, working::Answering};
    let dir = tempfile::tempdir().unwrap();
    for stop in [false, true] {
        let (mut screen, _) = Reader::sit((80, 24), Vec::new());
        let spot = steering_spot(dir.path(), channel().0);
        let cancel = eva_harness::Cancel::new();
        let input = &InTurn::default();
        let mut worker = Answering {
            steering: Some(input), stop: &mut |by_person| { assert!(by_person); cancel.stop_by_person() },
            spot, ask: None, waiting: Vec::new(), handoff_blocker: None,
        };
        let mut waiting = Waiting::with(false, vec!["later".into()]);
        let steer = Action::Submit("/steer /mode full".into());
        assert_eq!(pressed(&mut screen, steer, &mut waiting, &mut worker).unwrap(), Pressed::On);
        assert!(!cancel.is_stopped());
        assert_eq!(waiting.messages, [Message::from("later")]);
        if stop {
            assert_eq!(pressed(&mut screen, Action::Escape, &mut waiting, &mut worker).unwrap(), Pressed::Stop);
            assert!(cancel.is_by_person());
            let mut session = eva_harness::Session::create(dir.path(), "stopped").unwrap();
            assert!(input.deliver(&mut session, &cancel, 4096).unwrap().is_none());
            assert!(waiting.end(&mut screen, Some(input), false).unwrap().is_empty());
            let draft = screen.editor().message();
            assert_eq!(draft.text, "/mode full\nlater");
            assert!(draft.plain);
        } else {
            let next = waiting.end(&mut screen, Some(input), false).unwrap();
            assert_eq!(next, [Message { plain: true, .."/mode full".into() }, Message::from("later")]);
        }
    }
}

#[test]
fn steering_unsupported_work_files_and_commands_never_interrupts_or_loses_them() {
    use super::super::{local::InTurn, working::{Answering, Steering}};
    let dir = tempfile::tempdir().unwrap();
    let (mut screen, _) = Reader::sit((80, 24), Vec::new());
    let mut attached = Message::from("Look");
    attached.files.push(eva_tui::Attached { word: "File", name: "notes.txt".into(), path: dir.path().join("notes.txt") });
    for first in [attached, "!echo hello".into(), "/model".into(), "ultrathink".into(), "unsupported".into()] {
        let input = &InTurn::default();
        let mut worker = Answering {
            steering: (first.text != "unsupported").then_some(input as &dyn Steering),
            stop: &mut |_| panic!("never stop for a queued message"),
            spot: steering_spot(dir.path(), channel().0), ask: None, waiting: Vec::new(), handoff_blocker: None,
        };
        let mut waiting = Waiting::with(false, vec![first.clone(), "later".into()]);
        assert!(!waiting.can_steer_queue(worker.steering));
        pressed(&mut screen, Action::Submit("/steer".into()), &mut waiting, &mut worker).unwrap();
        assert!(input.ready());
        assert_eq!(waiting.end(&mut screen, worker.steering, false).unwrap(), [first, "later".into()]);
    }
}

#[test]
fn a_question_names_who_asks_and_a_folder_only_when_it_is_another_one() {
    assert_eq!(asked("", "Run a command for up to 5 minutes"), "Eva wants to run a command for up to 5 minutes");
    assert_eq!(asked("", "Run a command?"), "Eva wants to run a command");
    assert_eq!(asked("", "Delete the folder data?"), "Delete the folder data?");
    assert_eq!(asked("Scout", "Change shop.txt"), "Scout wants to change shop.txt");
    assert_eq!(asked("Eva", "Eva wants to write a file"), "Eva wants to write a file");
    let own = std::path::Path::new("/home/user/demo-repo");
    let step = |folder: &str| without_own_folder(format!("make check\nin the folder {folder}"), own);
    assert_eq!(step("/home/user/demo-repo"), "make check");
    for other in ["/home/user", "/home/user/demo-repo/web", "web"] {
        assert!(step(other).ends_with(&format!("\nin the folder {other}")));
    }
    let whole = "It names no folder to run in.\nAll that follows is the command:\nrm a\nin the folder /home/user/demo-repo";
    assert_eq!(without_own_folder(whole.into(), own), whole, "the end of a command stays");
    assert!(without_own_folder("ls\nin the folder ".into(), std::path::Path::new("")).contains("in the folder"));
}

#[test]
fn slow_model_status_shows_only_one_time_in_the_work_row() {
    for (message, want, bad) in [
        ("Still waiting for the model, 30 seconds", "Still waiting for the model · 3", "30 seconds"),
        ("Still writing, 3 minutes", "Still writing · 3 min", "3 minutes"),
        ("Still thinking, 1 minute", "Still thinking · 1 min", "1 minute"),
    ] {
        let (send, events) = channel();
        send.send(TurnEvent::Doing(message.into())).unwrap();
        let (mut screen, paper) = Reader::sit((80, 24), vec![("Esc stops", Vec::new())]);
        let end = send.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1_150));
            let _ = end.send(TurnEvent::Done(None));
        });
        watch(&mut screen, &events, false, &mut Facts::default(), &mut || {}).unwrap();
        screen.close().unwrap();
        let bytes = paper.text();
        assert!(bytes.contains(want) && !bytes.contains(bad), "{message}:\n{bytes}");
    }
}

// The reader types one key per poll. On a busy runner it can still be typing
// when a fixed timer ends the turn. Complete the fake job when the reader sees
// the requested view. Reader itself also has a deadline for missing output.
fn finish_when_visible(send: Sender<TurnEvent>, screen: eva_tui::testing::Paper, words: &'static str) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let started = Instant::now();
        while !screen.text().contains(words) && started.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = send.send(TurnEvent::Done(None));
    })
}

#[test]
fn usage_while_eva_works_shows_the_numbers_of_now() {
    let dir = tempfile::tempdir().unwrap();
    let (send, events) = channel();
    let tokens = eva_turns::gauges::Tokens { read: 4_200, written: 30, ..Default::default() };
    send.send(TurnEvent::Gauges(Box::new(Gauges { tokens, ..Gauges::default() }))).unwrap();
    send.send(TurnEvent::Step(Step { kind: StepKind::Run, ..Step::said("s1", StepState::Running, "Running sleep 10") })).unwrap();
    let (mut screen, paper) = Reader::sit((80, 24), vec![
        ("Running sleep 10", eva_tui::testing::line("/usage")),
        ("4.2k tokens", eva_tui::testing::line("/settings")),
        ("What should be different?", vec![eva_tui::testing::press(eva_tui::KeyCode::Esc)]),
    ]);
    let job = finish_when_visible(send.clone(), paper.clone(), "What should be different?");
    let mut stop = |_| {};
    let asking = Arc::new(crate::asking_off::LocalAsking::new(dir.path().to_path_buf(), send.clone(), (false, false)));
    let spot = super::super::commands::shared::Spot {
        surface: super::super::commands::Surface::Local,
        #[cfg(feature = "full")]
        eva: None,
        #[cfg(feature = "full")]
        of: super::super::commands::eva::Of::Nothing,
        folder: Some(dir.path().to_path_buf()),
        asks: super::super::commands::shared::Asks::Local(Arc::clone(&asking)),
        modes: super::super::commands::shared::Modes::Local(asking),
        gauges: Gauges { model: Some("Demo 32B".into()), ..Gauges::default() },
        plan: Vec::new(),
        session: None,
        #[cfg(feature = "full")]
        page: String::new(),
        #[cfg(feature = "full")]
        history: eva_tui::History::for_folder(dir.path(), "demo"),
    };
    let mut worker = super::super::working::Answering { steering: None, stop: &mut stop, spot, ask: None, waiting: Vec::new(), handoff_blocker: None };
    let watched = watch(&mut screen, &events, false, &mut Facts::default(), &mut worker).unwrap();
    job.join().unwrap();
    screen.close().unwrap();
    let bytes = paper.text();
    assert!(watched.waiting.is_empty(), "it does not wait for the end");
    assert!(bytes.contains("Demo 32B · this chat"), "the numbers do not name the model: {bytes}");
    assert!(bytes.contains("This conversation") && bytes.contains("4.2k tokens"), "{bytes}");
}

#[test]
fn help_while_working_includes_own_commands() {
    let dir = tempfile::tempdir().unwrap();
    let commands_dir = dir.path().join(".eva/commands");
    std::fs::create_dir_all(&commands_dir).unwrap();
    std::fs::write(commands_dir.join("news.md"), "---\ndescription: Say what changed\n---\nWrite release notes.\n").unwrap();
    let (send, events) = channel();
    send.send(TurnEvent::Step(Step { kind: StepKind::Run, ..Step::said("s1", StepState::Running, "Running sleep 10") })).unwrap();
    let (mut screen, paper) = Reader::sit((80, 24), vec![("Running sleep 10", eva_tui::testing::line("/help"))]);
    let job = finish_when_visible(send.clone(), paper.clone(), "Say what changed");
    let mut stop = |_| {};
    let asking = Arc::new(crate::asking_off::LocalAsking::new(dir.path().to_path_buf(), send.clone(), (false, false)));
    let spot = super::super::commands::shared::Spot {
        surface: super::super::commands::Surface::Local,
        #[cfg(feature = "full")]
        eva: None,
        #[cfg(feature = "full")]
        of: super::super::commands::eva::Of::Nothing,
        folder: Some(dir.path().to_path_buf()),
        asks: super::super::commands::shared::Asks::Local(Arc::clone(&asking)),
        modes: super::super::commands::shared::Modes::Local(asking),
        gauges: Gauges::default(),
        plan: Vec::new(),
        session: None,
        #[cfg(feature = "full")]
        page: String::new(),
        #[cfg(feature = "full")]
        history: eva_tui::History::for_folder(dir.path(), "demo"),
    };
    let mut worker = super::super::working::Answering { steering: None, stop: &mut stop, spot, ask: None, waiting: Vec::new(), handoff_blocker: None };
    watch(&mut screen, &events, false, &mut Facts::default(), &mut worker).unwrap();
    job.join().unwrap();
    screen.close().unwrap();
    let bytes = paper.text();
    assert!(bytes.contains("Your own") && bytes.contains("/news") && bytes.contains("Say what changed"), "{bytes}");
}

#[test]
fn ctrl_d_while_working_stops_and_leaves() {
    let (send, events) = channel();
    send.send(TurnEvent::Step(Step { kind: StepKind::Run, ..Step::said("s1", StepState::Running, "Running sleep 10") })).unwrap();
    let (mut screen, _paper) = Reader::sit((80, 24), vec![("Running sleep 10", vec![ctrl('d')])]);
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mark = Arc::clone(&stopped);
    let end = send.clone();
    std::thread::spawn(move || {
        // Safety net if Ctrl+D is ignored so the test fails promptly instead of hanging.
        std::thread::sleep(Duration::from_millis(600));
        let _ = end.send(TurnEvent::Done(None));
    });
    let watched = watch(&mut screen, &events, false, &mut Facts::default(), &mut || mark.store(true, std::sync::atomic::Ordering::SeqCst)).unwrap();
    screen.close().unwrap();
    assert!(stopped.load(std::sync::atomic::Ordering::SeqCst), "Ctrl+D must stop the running turn");
    assert!(watched.leave, "Ctrl+D on an empty line while working must leave");
}

#[test]
fn the_end_row_counts_helper_steps_alongside_own_steps() {
    let (rows, _) = turn((80, 24), &mut Facts::default(), Vec::new(), |send| {
        for name in ["a.rs", "b.rs"] {
            let step = over(StepKind::Read, &format!("Read {name}"));
            send.send(TurnEvent::Step(Step { state: StepState::Running, ..step.clone() })).unwrap();
            send.send(TurnEvent::Step(step)).unwrap();
        }
        send.send(TurnEvent::Helper(HelperRow {
            id: "h1".into(), name: "Rates".into(), state: StepState::Done, steps: 10, time: Some(Duration::from_secs(12)), ..HelperRow::default()
        })).unwrap();
        send.send(TurnEvent::Helper(HelperRow {
            id: "h2".into(), name: "Payments".into(), state: StepState::Done, steps: 8, time: Some(Duration::from_secs(9)), ..HelperRow::default()
        })).unwrap();
        send.send(TurnEvent::Text("All checked.".into())).unwrap();
        send.send(TurnEvent::Done(None)).unwrap();
    });
    let end = rows.iter().find(|r| r.starts_with("▪ Done · ")).unwrap_or_else(|| panic!("missing end row: {rows:#?}"));
    assert!(end.contains("20 steps"), "expected 2 own + 18 helper = 20 steps in {end:?}");
    let clock = end.rsplit(" · ").next().unwrap_or("");
    assert!(clock.len() == 5 && clock.as_bytes()[2] == b':', "expected HH:MM in {end:?}");
}

#[test]
fn working_row_names_ctrl_b_only_after_20_seconds() {
    assert_eq!(stop_hint(false, false, true, Duration::from_secs(0)), "Esc stops");
    assert_eq!(stop_hint(false, false, true, Duration::from_secs(19)), "Esc stops");
    assert!(stop_hint(false, false, true, Duration::from_secs(20)).contains("Ctrl+B"));
    assert_eq!(stop_hint(false, false, false, Duration::from_secs(30)), "Esc stops");
    assert_eq!(stop_hint(true, false, true, Duration::from_secs(30)), "Esc stops, Ctrl+C leaves");
    assert_eq!(stop_hint(false, true, true, Duration::from_secs(30)), "Ctrl+C again leaves");
}

#[cfg(feature = "full")]
#[test]
fn ctrl_b_in_the_middle_of_a_step_moves_work_to_background() {
    let dir = tempfile::tempdir().unwrap();
    let (send, events) = channel();
    let asking = Arc::new(crate::asking_off::LocalAsking::new(dir.path().to_path_buf(), send.clone(), (false, false)));
    send.send(TurnEvent::Step(Step { kind: StepKind::Run, ..Step::said("s1", StepState::Running, "Running cargo test") })).unwrap();
    let (mut screen, _paper) = Reader::sit((80, 24), vec![("Running cargo test", vec![ctrl('b')])]);
    let end = send.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(600));
        let _ = end.send(TurnEvent::Done(None));
    });
    let mut stop = |by_person: bool| assert!(!by_person, "a handoff must preserve the request");
    let spot = super::super::commands::shared::Spot {
        surface: super::super::commands::Surface::Local,
        eva: None,
        of: super::super::commands::eva::Of::Nothing,
        folder: Some(dir.path().to_path_buf()),
        asks: super::super::commands::shared::Asks::Local(Arc::clone(&asking)),
        modes: super::super::commands::shared::Modes::Local(asking),
        gauges: Gauges::default(),
        plan: Vec::new(),
        session: None,
        page: String::new(),
        history: eva_tui::History::for_folder(dir.path(), "demo"),
    };
    let mut worker = super::super::working::Answering { steering: None, stop: &mut stop, spot, ask: None, waiting: Vec::new(), handoff_blocker: None };
    let watched = watch(&mut screen, &events, false, &mut Facts::default(), &mut worker).unwrap();
    screen.close().unwrap();
    assert!(watched.leave && watched.background, "Ctrl+B mid-step must trigger background handoff");
}

#[cfg(feature = "full")]
#[test]
fn background_blocker_warns_without_stopping_or_showing_hint() {
    fn can_bg<K: Keys, W: Write>(worker: &impl Worker<K, W>, _: &Screen<K, W>) -> bool {
        worker.can_background()
    }
    let dir = tempfile::tempdir().unwrap();
    let (send, events) = channel();
    let asking = Arc::new(crate::asking_off::LocalAsking::new(dir.path().to_path_buf(), send.clone(), (false, false)));
    send.send(TurnEvent::Step(Step { kind: StepKind::Run, ..Step::said("s1", StepState::Running, "Running cargo test") })).unwrap();
    let (mut screen, paper) = Reader::sit((80, 24), vec![("Running cargo test", vec![ctrl('b')])]);
    let end = send.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(600));
        let _ = end.send(TurnEvent::Done(None));
    });
    let mut stopped = false;
    let mut stop = |_| {
        stopped = true;
    };
    let spot = super::super::commands::shared::Spot {
        surface: super::super::commands::Surface::Local,
        eva: None,
        of: super::super::commands::eva::Of::Nothing,
        folder: Some(dir.path().to_path_buf()),
        asks: super::super::commands::shared::Asks::Local(Arc::clone(&asking)),
        modes: super::super::commands::shared::Modes::Local(asking),
        gauges: Gauges::default(),
        plan: Vec::new(),
        session: None,
        page: String::new(),
        history: eva_tui::History::for_folder(dir.path(), "demo"),
    };
    let mut worker = super::super::working::Answering {
        steering: None,
        stop: &mut stop,
        spot,
        ask: None,
        waiting: Vec::new(),
        handoff_blocker: Some("Full access (/yolo) cannot be moved into the background.".into()),
    };
    assert!(!can_bg(&worker, &screen));
    let watched = watch(&mut screen, &events, false, &mut Facts::default(), &mut worker).unwrap();
    screen.close().unwrap();
    assert!(!watched.background, "blocked session must not trigger background handoff");
    assert!(!watched.leave, "blocked session must stay running in terminal");
    assert!(!stopped, "blocked Ctrl+B must not stop the running turn");
    let rendered = paper.text();
    assert!(rendered.contains("Cannot move into the background"), "{rendered}");
}

fn test_view<'a, K: Keys, W: Write>(screen: &Screen<K, W>, facts: &'a mut Facts) -> View<'a> {
    let now = Instant::now();
    View {
        paint: screen.paint(),
        markdown: Markdown::new(screen.columns(), screen.paint()),
        images: InlineImages::Off,
        image_source: &images::LocalImages,
        allow_local_images: false,
        shown_images: HashSet::new(),
        pending_tool_image: None,
        tool_image_shown: false,
        image_attempts: 0,
        thought: Markdown::new(screen.columns(), Paint::PLAIN),
        thinking: false,
        show_thinking: false,
        work: Work { doing: Doing::Thinking, since: now, heard: now, stop: "" },
        since: now,
        asked: Duration::ZERO,
        steps: Steps::default(),
        began: HashMap::new(),
        answered: None,
        done: Tally::default(),
        mode: Allowed::default(),
        said_end: false,
        planned: None,
        helpers: super::super::helpers_window::TurnHelpers::begin(facts),
        seen: HashSet::new(),
        above: Above::Other,
        cost: facts.gauges.cost,
        facts,
        waiting: Waiting::with(false, Vec::new()),
    }
}

#[test]
fn still_waiting_for_model_keeps_waiting_for_google_and_its_time() {
    let (mut screen, _paper) = Reader::sit((80, 24), Vec::new());
    let mut facts = Facts::default();
    let mut view = test_view(&screen, &mut facts);
    view.doing("Waiting for Google");
    let started = Instant::now() - Duration::from_secs(12);
    view.work.since = started;
    assert_eq!(view.work.doing, Doing::Waiting("Waiting for Google".into()));

    view.doing("Still waiting for the model, 30 seconds");
    assert_eq!(view.work.doing, Doing::Waiting("Waiting for Google".into()));
    assert_eq!(view.work.since, started, "periodic sign of life must not reset wait start time");

    // An empty thought does not clear the wait; real thinking or text does.
    view.show(&mut screen, TurnEvent::Thinking(String::new()), &mut || {}).unwrap();
    assert_eq!(view.work.doing, Doing::Waiting("Waiting for Google".into()));
    view.show(&mut screen, TurnEvent::Thinking("Looking at it".into()), &mut || {}).unwrap();
    assert_eq!(view.work.doing, Doing::Thinking);
    view.doing("Waiting for Google");
    assert_eq!(view.work.doing, Doing::Waiting("Waiting for Google".into()));
    view.show(&mut screen, TurnEvent::Text("Hello".into()), &mut || {}).unwrap();
    assert_eq!(view.work.doing, Doing::Writing);
    screen.close().unwrap();
}

#[test]
fn waiting_for_google_row_disappears_after_turn_and_works_in_words_motion() {
    // Normal screen (80x24): shows waiting words while working, neither remains once finished.
    let (send, events) = channel();
    send.send(TurnEvent::Doing("Waiting for Google's sign-in".into())).unwrap();
    let (mut screen, paper) = Reader::sit((80, 24), vec![("Waiting for Google's sign-in", Vec::new())]);
    let worker = send.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        let _ = worker.send(TurnEvent::Doing("Waiting for Google".into()));
        std::thread::sleep(Duration::from_millis(120));
        let _ = worker.send(TurnEvent::Text("Ready.".into()));
        let _ = worker.send(TurnEvent::Done(None));
    });
    watch(&mut screen, &events, false, &mut Facts::default(), &mut || {}).unwrap();
    screen.close().unwrap();
    let raw = paper.text();
    assert!(raw.contains("Waiting for Google's sign-in"), "missing sign-in wait:\n{raw}");
    assert!(raw.contains("Waiting for Google"), "missing Google wait:\n{raw}");
    let mut term = Term::new(80, 24);
    term.feed(raw.as_bytes());
    let final_screen = term.all().join("\n");
    assert!(final_screen.contains("Ready."), "{final_screen}");
    assert!(!final_screen.contains("Waiting for Google"), "wait row stayed on screen:\n{final_screen}");

    // Motion::Words prints plain lines without redraw escape codes.
    let (send2, events2) = channel();
    send2.send(TurnEvent::Doing("Waiting for Google's sign-in".into())).unwrap();
    send2.send(TurnEvent::Doing("Waiting for Google".into())).unwrap();
    send2.send(TurnEvent::Text("Ready.".into())).unwrap();
    send2.send(TurnEvent::Done(None)).unwrap();
    let (mut words_screen, words_paper) = Reader::sit((80, 24), Vec::new());
    words_screen.set_motion(eva_tui::Motion::Words);
    watch(&mut words_screen, &events2, false, &mut Facts::default(), &mut || {}).unwrap();
    words_screen.close().unwrap();
    let words_out = words_paper.text();
    assert!(words_out.contains("Ready."), "{words_out}");
    assert!(!words_out.contains('\x1b'), "Motion::Words must emit no escape sequences: {words_out:?}");
}

#[test]
fn helper_summary_is_not_repeated_in_interactive_chat_but_kept_in_run_words_and_steps() {
    let send_helpers = |send: &Sender<TurnEvent>| {
        let task_step = Step {
            kind: StepKind::Helper,
            time: Some(Duration::from_secs(31)),
            ..Step::said("task_1", StepState::Done, "4 of 4 helpers finished")
        };
        send.send(TurnEvent::Step(Step { state: StepState::Running, ..task_step.clone() })).unwrap();
        for (i, name) in ["Benchmarks", "Prices", "Licences", "Speed"].iter().enumerate() {
            send.send(TurnEvent::Helper(HelperRow {
                id: format!("h{}", i + 1),
                name: (*name).into(),
                state: StepState::Done,
                steps: 6,
                time: Some(Duration::from_secs(31)),
                ..HelperRow::default()
            })).unwrap();
        }
        send.send(TurnEvent::Step(task_step)).unwrap();
        send.send(TurnEvent::Text("Comparison ready.".into())).unwrap();
        send.send(TurnEvent::Done(None)).unwrap();
    };

    // 1) Interactive screen: only the post-answer summary stays; Ctrl+O facts.steps keeps the step row.
    let mut facts = Facts::default();
    let (rows, _) = turn((80, 24), &mut facts, Vec::new(), send_helpers);
    let shown = rows.join("\n");
    assert!(shown.contains("4 helpers · 24 steps · 31 s · ← shows them"), "{shown}");
    assert!(!shown.contains("4 of 4 helpers finished"), "duplicate step row must be hidden:\n{shown}");
    assert!(facts.steps.iter().any(|s| s.label == "4 of 4 helpers finished"), "Ctrl+O keeps step row");

    // 2) `eva run` (`without_input`): keeps the step row, omits `← shows them`.
    let (send, events) = channel();
    send_helpers(&send);
    let paper = eva_tui::testing::Paper::default();
    let mut screen = Screen::new(eva_tui::testing::Script::new().sized(80, 24), paper.clone(), Paint::PLAIN, eva_tui::Editor::default()).without_input();
    watch(&mut screen, &events, false, &mut Facts::default(), &mut || {}).unwrap();
    screen.close().unwrap();
    let run_shown = eva_tui::testing::show(paper.text().as_bytes(), 80).join("\n");
    assert!(run_shown.contains("✓ 4 of 4 helpers finished · 31 s"), "{run_shown}");
    assert!(!run_shown.contains("← shows them"), "{run_shown}");

    // 3) Motion::Words: keeps the step row, omits `← shows them`.
    let (send, events) = channel();
    send_helpers(&send);
    let paper = eva_tui::testing::Paper::default();
    let mut screen = Screen::new(eva_tui::testing::Script::new().sized(80, 24), paper.clone(), Paint::PLAIN, eva_tui::Editor::default());
    screen.set_motion(eva_tui::Motion::Words);
    watch(&mut screen, &events, false, &mut Facts::default(), &mut || {}).unwrap();
    screen.close().unwrap();
    let words_shown = paper.text();
    assert!(words_shown.contains("✓ 4 of 4 helpers finished · 31 s"), "{words_shown}");
    assert!(!words_shown.contains("← shows them"), "{words_shown}");
}

#[test]
fn note_before_answer_leaves_exactly_one_empty_line_and_no_doubles() {
    // Pre-turn note printed via screen.say (like judge hint) before watch() starts.
    let (send, events) = channel();
    send.send(TurnEvent::Text("First line of answer.".into())).unwrap();
    send.send(TurnEvent::Done(None)).unwrap();
    let paper = eva_tui::testing::Paper::default();
    let mut screen = Screen::new(eva_tui::testing::Script::new().sized(80, 24), paper.clone(), Paint::PLAIN, eva_tui::Editor::default());
    super::super::show_own(&mut screen, "hello").unwrap();
    screen.say("No judge that passed Eva's test looks at commands here.", Paint::dim).unwrap();
    watch(&mut screen, &events, false, &mut Facts::default(), &mut || {}).unwrap();
    screen.close().unwrap();
    let mut term = Term::new(80, 24);
    term.feed(paper.text().as_bytes());
    let rows: Vec<String> = term.all().iter().map(|r| r.trim_end().to_string()).collect();
    let note_idx = rows.iter().position(|r| r.contains("No judge that passed")).expect(&rows.join("\n"));
    assert_eq!(rows[note_idx + 1], "", "empty line between note and answer: {rows:#?}");
    assert_eq!(rows[note_idx + 2], "First line of answer.", "{rows:#?}");
    assert!(!rows.windows(2).any(|w| w[0].is_empty() && w[1].is_empty()), "no double empty lines: {rows:#?}");

    // TurnEvent::Note right before TurnEvent::Text also leaves one empty line and no double empty lines.
    let (rows2, _) = turn((80, 24), &mut Facts::default(), Vec::new(), |send| {
        send.send(TurnEvent::Note("Made room in the conversation.".into())).unwrap();
        send.send(TurnEvent::Text("Answer after note.".into())).unwrap();
        send.send(TurnEvent::Done(None)).unwrap();
    });
    let idx2 = rows2.iter().position(|r| r == "Made room in the conversation.").expect(&rows2.join("\n"));
    assert_eq!(rows2[idx2 + 1], "", "{rows2:#?}");
    assert_eq!(rows2[idx2 + 2], "Answer after note.", "{rows2:#?}");
    assert!(!rows2.windows(2).any(|w| w[0].is_empty() && w[1].is_empty()), "no double empty lines: {rows2:#?}");
}

#[test]
fn working_row_timer_counts_from_helper_call_and_does_not_reset_between_helpers() {
    let (mut screen, _) = Reader::sit((80, 24), Vec::new());
    let mut facts = Facts::default();
    let mut view = test_view(&screen, &mut facts);
    let task = Step { kind: StepKind::Helper, ..Step::said("t1", StepState::Running, "Starting 2 helpers") };
    let before = Instant::now();
    view.show(&mut screen, TurnEvent::Step(task.clone()), &mut || {}).unwrap();
    let started = view.work.since;
    assert_eq!(view.work.doing, Doing::Helpers);
    assert!(started >= before && started <= Instant::now(), "the timer starts with the helper call");

    // A redraw after the second helper starts can still show 1 s. Sample whole
    // frames at known times instead of searching a stream of partial redraws.
    let helper = |name: &str, state, doing: &str| HelperRow {
        id: name.into(), name: name.into(), state, doing: doing.into(), ..HelperRow::default()
    };
    let mut frame = |rows: [HelperRow; 2], ms| {
        for row in rows {
            view.show(&mut screen, TurnEvent::Helper(row), &mut || {}).unwrap();
            assert_eq!(view.work.since, started, "a helper update restarted the timer");
        }
        view.status(&mut screen, &mut || {});
        let zone = screen.zone_now();
        assert_eq!(zone.work.as_ref().unwrap().since, started);
        let rows = zone.around(started + Duration::from_millis(ms), eva_tui::Motion::Full, 80, 24, 1);
        rows.above.iter().map(Line::plain).collect::<Vec<_>>().join("\n")
    };
    let one = frame([helper("First", StepState::Running, "works"), helper("Second", StepState::Waiting, "waits for its turn")], 1_100);
    assert!(one.lines().any(|line| line.contains("First") && line.contains("works")), "{one}");
    assert!(one.contains("Second waits for its turn") && one.contains("Waiting for the helpers · 1 s"), "{one}");

    let two = frame([helper("First", StepState::Done, ""), helper("Second", StepState::Running, "works")], 2_250);
    assert!(two.contains("Second works") && two.contains("Waiting for the helpers · 2 s"), "{two}");
    assert!(!two.contains("Waiting for the helpers · 1 s"), "timer reset between helpers:\n{two}");

    view.show(&mut screen, TurnEvent::Helper(helper("Second", StepState::Done, "")), &mut || {}).unwrap();
    view.show(&mut screen, TurnEvent::Step(Step { state: StepState::Done, ..task }), &mut || {}).unwrap();
    assert_ne!(view.work.doing, Doing::Helpers);
    screen.close().unwrap();
}

#[test]
fn the_instruction_after_a_program_declines_is_queued_as_text() {
    let (send, events) = channel();
    let (mut screen, _paper) = Reader::sit((80, 24), vec![]);
    let words = "!test is an example, explain it first";
    send.send(TurnEvent::FollowUp(words.into())).unwrap();
    send.send(TurnEvent::Done(None)).unwrap();
    let result = watch(&mut screen, &events, false, &mut Facts::default(), &mut || {}).unwrap();
    assert_eq!(result.waiting, vec![Message { text: words.into(), plain: true, ..Message::default() }]);
}

struct FakeImages {
    calls: Mutex<Vec<(std::path::PathBuf, String)>>,
    available: bool,
}

impl FakeImages {
    fn new(available: bool) -> Self {
        Self { calls: Mutex::new(Vec::new()), available }
    }

    fn calls(&self) -> Vec<(std::path::PathBuf, String)> {
        self.calls.lock().unwrap().clone()
    }
}

impl images::ImageSource for FakeImages {
    fn load(&self, project_folder: &std::path::Path, target: &str) -> Option<eva_tui::InlinePicture> {
        self.calls.lock().unwrap().push((project_folder.to_path_buf(), target.to_string()));
        self.available.then(|| eva_tui::InlinePicture::from_png(images::TINY_PNG)).flatten()
    }
}

#[test]
fn inline_images_stream_from_conversation_folder_preserve_fallback_and_cap_attempts() {
    let folder = std::path::PathBuf::from("/home/user/demo-repo");
    let mut facts = Facts { place: super::super::place::Place::of(&folder), ..Facts::default() };

    // 1. Streaming split across chunks & EOF, plus fenced code, thinking, and >3 attempts.
    let source = FakeImages::new(true);
    let (send, events) = channel();
    for piece in [
        "# Overview\n\n![First](.eva/",
        "one.png)\n\n```md\n![Example](.eva/example.png)\n```\n",
        "![Second](.eva/two.png)\n![Third](.eva/three.png)\n![Fourth](.eva/four.png)",
    ] {
        send.send(TurnEvent::Text(piece.into())).unwrap();
    }
    send.send(TurnEvent::Thinking("![Thought](.eva/thought.png)\n".into())).unwrap();
    send.send(TurnEvent::Done(None)).unwrap();

    let (mut screen, paper) = Reader::sit((80, 24), Vec::new());
    screen.set_paint(Paint::basic(true));
    watch_with(&mut screen, &events, true, &mut facts, &mut || {}, InlineImages::On(ImageProtocol::Kitty), &source).unwrap();
    screen.close().unwrap();

    let calls = source.calls();
    assert_eq!(
        calls,
        vec![
            (folder.clone(), ".eva/one.png".into()),
            (folder.clone(), ".eva/two.png".into()),
            (folder.clone(), ".eva/three.png".into()),
        ],
        "must load from facts.place.path, ignore fenced/thoughts, and cap at 3 attempts"
    );
    let raw = paper.text();
    let plain = eva_tui::clean(&raw);
    assert!(plain.contains("Overview"), "{plain}");
    assert!(plain.contains("![Example](.eva/example.png)"), "fenced example stays literal: {plain}");
    assert!(plain.contains("Fourth (.eva/four.png)") && !plain.contains("!Fourth"), "fourth uses clean fallback: {plain}");
    assert!(!raw.as_bytes().windows(4).any(|w| w == b"\x89PNG"), "no raw PNG bytes in terminal text");

    // 2. Unavailable file keeps alt and path without orphan '!', preserving surrounding text.
    let missing = FakeImages::new(false);
    let (send, events) = channel();
    send.send(TurnEvent::Text("# Heading\n\n![Missing chart](.eva/missing.png)\n\nAfter.".into())).unwrap();
    send.send(TurnEvent::Done(None)).unwrap();
    let (mut screen, paper) = Reader::sit((80, 24), Vec::new());
    screen.set_paint(Paint::basic(true));
    watch_with(&mut screen, &events, false, &mut facts, &mut || {}, InlineImages::On(ImageProtocol::Iterm), &missing).unwrap();
    screen.close().unwrap();
    let plain = eva_tui::clean(&paper.text());
    assert!(plain.contains("Heading") && plain.contains("Missing chart (.eva/missing.png)") && plain.contains("After."), "{plain}");
    assert!(!plain.contains("!Missing chart"), "no orphan bang: {plain}");

    // 3. Replay via show_lines never emits inline images.
    let (mut screen, paper) = Reader::sit((80, 24), Vec::new());
    screen.set_paint(Paint::basic(true));
    show_lines(&mut screen, std::iter::once((false, "![Past](.eva/past.png)".into()))).unwrap();
    screen.close().unwrap();
    let replay = eva_tui::clean(&paper.text());
    assert!(replay.contains("Past (.eva/past.png)") && !replay.contains("!Past"), "{replay}");
}

#[cfg(feature = "full")]
#[test]
fn remote_project_never_loads_local_inline_images() {
    struct RemoteApi;
    impl super::super::api::ChatApi for RemoteApi {
        fn base_url(&self) -> String { "https://example.com:4310".into() }
        fn send(&self, _: &str, _: &str, _: &[(&str, &str)], _: Option<&serde_json::Value>) -> Result<(u16, serde_json::Value), super::super::api::Refusal> {
            Err(super::super::api::Refusal::lost("unused".into()))
        }
        fn stream(&self, _: &str, _: &[(&str, &str)], _: &serde_json::Value) -> Result<super::super::api::Stream, super::super::api::Refusal> {
            Err(super::super::api::Refusal::lost("unused".into()))
        }
    }

    let folder = std::path::PathBuf::from("/home/user/demo-repo");
    let mut facts = Facts { place: super::super::place::Place::of(&folder), ..Facts::default() };
    let source = FakeImages::new(true);
    let (send, events) = channel();
    send.send(TurnEvent::Text("![Chart](.eva/chart.png)".into())).unwrap();
    send.send(TurnEvent::Done(None)).unwrap();
    let (mut screen, paper) = Reader::sit((80, 24), Vec::new());
    screen.set_paint(Paint::basic(true));
    let mut stop = |_| {};
    let spot = super::super::commands::shared::Spot {
        surface: super::super::commands::Surface::Chat,
        eva: Some(Arc::new(RemoteApi)),
        of: super::super::commands::eva::Of::Nothing,
        session: None,
        folder: None,
        asks: super::super::commands::shared::Asks::Nobody,
        modes: super::super::commands::shared::Modes::None(""),
        gauges: Gauges::default(),
        plan: Vec::new(),
        page: String::new(),
        history: eva_tui::History::for_folder(&std::env::temp_dir(), "eva-remote-img-test"),
    };
    let mut worker = super::super::working::Answering { steering: None, stop: &mut stop, spot, ask: None, waiting: Vec::new(), handoff_blocker: None };
    watch_with(&mut screen, &events, false, &mut facts, &mut worker, InlineImages::On(ImageProtocol::Kitty), &source).unwrap();
    screen.close().unwrap();
    assert!(source.calls().is_empty(), "remote project must never open local files");
    let plain = eva_tui::clean(&paper.text());
    assert!(plain.contains("Chart (.eva/chart.png)") && !plain.contains("!Chart"), "{plain}");
}

#[test]
fn chart_table_in_turn_preserves_surrounding_text_and_never_emits_raw_png_bytes() {
    let table = "# Shares\n\n| Team | Share |\n|---|---|\n| Product engineering | 35% |\n| Infrastructure | 25% |\n| Design | 20% |\n| Data | 12% |\n| Support | 8% |\n\nDone.";
    let source = FakeImages::new(true);
    let (send, events) = channel();
    send.send(TurnEvent::Text(table.into())).unwrap();
    send.send(TurnEvent::Done(None)).unwrap();

    let (mut screen, paper) = Reader::sit((80, 24), Vec::new());
    screen.set_paint(Paint::basic(true));
    watch_with(&mut screen, &events, false, &mut Facts::default(), &mut || {}, InlineImages::On(ImageProtocol::Kitty), &source).unwrap();
    screen.close().unwrap();

    let raw = paper.text();
    let plain = eva_tui::clean(&raw);
    assert!(plain.contains("Shares") && plain.contains("Product engineering") && plain.contains("Done."), "{plain}");
    assert!(!raw.as_bytes().windows(4).any(|w| w == b"\x89PNG"), "no raw PNG bytes in terminal output");
    assert!(source.calls().is_empty(), "table chart stays in memory without reading project files");
}

#[test]
fn local_png_read_offers_previews_once_without_opening_the_file() {
    let folder = tempfile::tempdir().unwrap();
    let mut facts = Facts { place: super::super::place::Place::of(folder.path()), ..Facts::default() };
    let source = FakeImages::new(true);
    for (mode, step, expected) in [
        (InlineImages::Off, StepState::Done, 0),
        (InlineImages::Offer, StepState::Refused, 0),
        (InlineImages::Offer, StepState::Done, 1),
        (InlineImages::Offer, StepState::Done, 0),
    ] {
        let (send, events) = channel();
        send.send(TurnEvent::ToolImage("preview.png".into())).unwrap();
        send.send(TurnEvent::Step(Step { kind: StepKind::Read, ..Step::said("r1", step, "Read preview.png") })).unwrap();
        send.send(TurnEvent::Done(None)).unwrap();
        let (mut screen, paper) = Reader::sit((80, 24), Vec::new());
        screen.set_paint(Paint::basic(true));
        watch_with(&mut screen, &events, false, &mut facts, &mut || {}, mode, &source).unwrap();
        screen.close().unwrap();
        let plain = eva_tui::clean(&paper.text());
        assert_eq!(plain.matches("EVA_INLINE_IMAGES=1").count(), expected, "{plain}");
    }
    assert!(source.calls().is_empty());
}

#[test]
fn ordinary_project_png_in_markdown_and_single_tool_completion_deduplicate_cleanly() {
    let base = tempfile::tempdir().unwrap();
    let folder = base.path().join("demo-repo");
    let mut facts = Facts { place: super::super::place::Place::of(&folder), ..Facts::default() };

    // 1. Successful read_file tool completion shows ONE project PNG; repeated read_file and
    // matching Markdown reference in the same turn do not stream duplicates.
    let source = FakeImages::new(true);
    let (send, events) = channel();
    send.send(TurnEvent::Step(Step { kind: StepKind::Read, ..Step::said("r1", StepState::Running, "Reading demo-scene/preview.png") })).unwrap();
    send.send(TurnEvent::ToolImage("demo-scene/preview.png".into())).unwrap();
    send.send(TurnEvent::Step(Step { kind: StepKind::Read, ..Step::said("r1", StepState::Done, "Read demo-scene/preview.png") })).unwrap();
    // Second read_file PNG in the same turn must not display a second tool image.
    send.send(TurnEvent::Step(Step { kind: StepKind::Read, ..Step::said("r2", StepState::Running, "Reading demo-scene/second.png") })).unwrap();
    send.send(TurnEvent::ToolImage("demo-scene/second.png".into())).unwrap();
    send.send(TurnEvent::Step(Step { kind: StepKind::Read, ..Step::said("r2", StepState::Done, "Read demo-scene/second.png") })).unwrap();
    // Model prose repeating the same PNG in Markdown must not stream a duplicate; a different
    // ordinary root PNG in Markdown still displays within the 3-image attempt budget.
    send.send(TurnEvent::Text("![Preview](./demo-scene/preview.png)\n![Root](preview.png)\n".into())).unwrap();
    send.send(TurnEvent::Done(None)).unwrap();

    let (mut screen, paper) = Reader::sit((80, 24), Vec::new());
    screen.set_paint(Paint::basic(true));
    watch_with(&mut screen, &events, false, &mut facts, &mut || {}, InlineImages::On(ImageProtocol::Kitty), &source).unwrap();
    screen.close().unwrap();

    assert_eq!(
        source.calls(),
        vec![
            (folder.clone(), "demo-scene/preview.png".into()),
            (folder.clone(), "preview.png".into()),
        ],
        "must show at most one tool PNG, skip duplicate Markdown target, and allow distinct root PNG"
    );
    let raw = paper.text();
    let plain = eva_tui::clean(&raw);
    assert!(plain.contains("Read demo-scene/preview.png"), "{plain}");
    assert!(plain.contains("Preview (./demo-scene/preview.png)"), "duplicate Markdown keeps clean fallback: {plain}");
    assert!(!raw.as_bytes().windows(4).any(|w| w == b"\x89PNG"));

    // 2. Failed or refused read step never displays a pending tool image.
    let source = FakeImages::new(true);
    let (send, events) = channel();
    send.send(TurnEvent::ToolImage("demo-scene/preview.png".into())).unwrap();
    send.send(TurnEvent::Step(Step { kind: StepKind::Read, ..Step::said("r3", StepState::Refused, "Not done: reading demo-scene/preview.png") })).unwrap();
    send.send(TurnEvent::Done(None)).unwrap();
    let (mut screen, _) = Reader::sit((80, 24), Vec::new());
    screen.set_paint(Paint::basic(true));
    watch_with(&mut screen, &events, false, &mut facts, &mut || {}, InlineImages::On(ImageProtocol::Kitty), &source).unwrap();
    screen.close().unwrap();
    assert!(source.calls().is_empty(), "refused step must never load tool image");
}

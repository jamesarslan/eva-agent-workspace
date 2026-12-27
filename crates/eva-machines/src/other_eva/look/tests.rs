use super::*;
use crate::other_eva::MAX_COPY;
use serde_json::json;

fn questions() -> [Look; 3] {
    [
        Look::SessionsFind { harness: None, words: None, project: None, before: None, limit: MAX_FOUND },
        Look::SessionHistory { id: "ab12".into(), before: Some(40), limit: MAX_TURNS },
        Look::ScreenText { id: "ab12".into() },
    ]
}

/// The longest answer to each question, with four bytes for each character.
fn longest() -> [Found; 3] {
    let long = |n: usize| "\u{1f980}".repeat(n + 1);
    let session = FoundSession {
        id: "a".repeat(64),
        harness: long(MAX_WORD),
        title: long(MAX_NAME),
        project: long(MAX_NAME),
        updated: Some("2026-12-04T08:00:00.000Z".into()),
        running: true,
        can_continue: false,
    };
    let turn = FoundTurn { number: u64::MAX, who: Who::Assistant, text: long(MAX_TURN), at: Some("2026-12-04T08:00:00.000Z".into()) };
    [
        Found::Sessions(Sessions { sessions: vec![session; MAX_FOUND + 1], next: Some("a".repeat(64)) }),
        Found::History(History { turns: vec![turn; MAX_TURNS + 1], more: false }),
        Found::Screen(Screen { text: long(MAX_SCREEN) }),
    ]
}

#[test]
fn every_question_has_its_name_and_unknown_fields_are_refused() {
    for (ask, name) in questions().iter().zip(Look::VERBS) {
        let sent = json!(ask);
        assert_eq!(sent["do"], name);
        assert!(ask.ok(), "{sent}");
        assert_eq!(&serde_json::from_value::<Look>(sent.clone()).unwrap(), ask);
        let mut more = sent;
        more["more"] = json!(1);
        assert!(serde_json::from_value::<Look>(more).is_err(), "{name}");
    }
    let short: Look = serde_json::from_value(json!({"do": "sessions_find", "limit": 1})).unwrap();
    assert!(short.ok(), "what is not asked for can be left out");
}

#[test]
fn a_question_has_a_size() {
    let find = |harness: Option<&str>, words: Option<&str>, before: Option<&str>, limit| Look::SessionsFind {
        harness: harness.map(Into::into), words: words.map(Into::into), project: None, before: before.map(Into::into), limit,
    };
    let long = "x".repeat(201);
    for wrong in [
        find(None, None, None, 0),
        find(None, None, None, MAX_FOUND + 1),
        find(Some(""), None, None, 1),
        find(None, Some(&long), None, 1),
        find(None, Some("one\ntwo"), None, 1),
        find(None, None, Some("--all"), 1),
        Look::SessionHistory { id: "../x".into(), before: None, limit: 1 },
        Look::SessionHistory { id: "x".into(), before: None, limit: MAX_TURNS + 1 },
        Look::ScreenText { id: "%1".into() },
    ] {
        assert!(!wrong.ok(), "{wrong:?}");
    }
}

#[test]
fn the_longest_answer_fits_the_connection_and_a_longer_one_is_refused() {
    for (ask, found) in questions().iter().zip(longest()) {
        assert_eq!(ask.read(json!(found)), None, "over the limit");
        let fitted = found.fit();
        let sent = json!({"ok": true, "answer": fitted});
        assert!(sent.to_string().len() < MAX_COPY, "{}", sent.to_string().len());
        assert_eq!(ask.read(sent["answer"].clone()), Some(fitted));
    }
    let [_, Found::History(part), _] = longest().map(Found::fit) else { panic!("a history") };
    assert!(part.more && part.turns.len() == MAX_TURNS);
}

#[test]
fn an_answer_to_another_question_or_with_hidden_text_is_none() {
    let [find, history, screen] = questions();
    assert_eq!(find.read(json!({"text": "ls"})), None);
    assert_eq!(history.read(json!({"turns": [], "more": false, "run": "ls"})), None);
    assert_eq!(screen.read(json!({"text": "\u{1b}[2Jgone"})), None);
    assert_eq!(screen.read(json!({"text": "one\n\ttwo"})), Some(Found::Screen(Screen { text: "one\n\ttwo".into() })));
    let mine = Found::Screen(Screen { text: "\u{1b}[2Jgone\r\n".into() }).fit();
    assert_eq!(mine, Found::Screen(Screen { text: "[2Jgone\n".into() }));
}

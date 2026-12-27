//! The judge in Chat, through whole turns.
use super::asking_off::{payload, Asks};
use super::*;
use crate::agent_spaces::access::Access;
use crate::approvals_exec::Decider;

#[test]
fn in_smart_the_judge_lets_a_step_run_and_stops_another_until_the_person_says_so() {
    let mut asks = Asks::new();
    eva_judge::made_up::judge(&asks.f.db.data_dir(), "seed.py");
    std::fs::create_dir_all(asks.f.project.join("old")).unwrap();
    let no = |db: &EvaDb| {
        let db = db.clone();
        move |cfg: &EvaConfig, id: &str| {
            let who = Decider { actor: "owner".into(), via: "test".into() };
            // The mode of the chat must not answer what the judge stopped.
            crate::approvals_exec::answer_waiting(&db, &crate::asking_off::Scope::chat("eva", payload(&db, id)["thread_id"].as_str().unwrap()), eva_approvals::Mode::Smart);
            assert_eq!(db.get_approval(id).unwrap().unwrap().status, "pending");
            crate::approvals_exec::decide(cfg, &db, id, false, None, &who, None).unwrap();
        }
    };
    let grey = "rm -rf old && touch made.txt";
    let chat = asks.chat();
    asks.f.db.project_access = Access::Smart;
    let db = asks.f.db.clone();
    let seen = asks.turn(&db, &chat, &[grey], &no(&db));
    assert!(seen.ran && seen.cards.is_empty(), "{:?}", seen.cards);

    let seen = asks.turn(&db, &asks.another(&chat), &["python3 seed.py; touch made.txt"], &no(&db));
    assert!(!seen.ran);
    assert_eq!(seen.cards[0]["why"], eva_approvals::reason::JUDGE_STOPS);
    assert_eq!(seen.cards.len(), 1);

    // In every other mode the judge has no say.
    asks.f.db.project_access = Access::Ask;
    let db = asks.f.db.clone();
    std::fs::create_dir_all(asks.f.project.join("old")).unwrap();
    let seen = asks.turn(&db, &asks.another(&chat), &[grey], &no(&db));
    assert!(!seen.ran && seen.cards.len() == 1);
    assert_eq!(eva_judge::Judge::new(&db.data_dir(), Default::default, Arc::new(eva_judge::Http::default())).last(9).len(), 2);
}

#[test]
fn a_new_install_without_a_judge_starts_chat_in_smart_and_keeps_explicit_accept_edits() {
    let mut asks = Asks::new();
    let data = asks.f.db.data_dir();
    std::fs::remove_file(data.join(eva_worklevel::LEVEL_FILE)).unwrap();
    eva_worklevel::set(&data, eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Setup).unwrap();
    let chat = asks.chat();
    let no = |db: &EvaDb| {
        let db = db.clone();
        move |cfg: &EvaConfig, id: &str| {
            let who = Decider { actor: "owner".into(), via: "test".into() };
            crate::approvals_exec::decide(cfg, &db, id, false, None, &who, None).unwrap();
        }
    };
    // Without a measured judge, Smart is still the starting mode, and at_start says no second model looks.
    let cfg = EvaConfig::default();
    let note = crate::second_look::at_start(&cfg, &asks.f.db, &eva_judge::Working::default()).unwrap();
    assert!(note.contains("no second model looks"), "{note}");
    asks.f.db.project_access = Access::Usual;
    let db = asks.f.db.clone();
    let seen = asks.turn(&db, &chat, &["echo x > made.txt"], &no(&db));
    assert!(seen.ran && seen.cards.is_empty());
    // Explicit Accept edits stays Accept edits and asks before non-edit commands.
    asks.f.db.project_access = Access::Edits;
    let db = asks.f.db.clone();
    let seen = asks.turn(&db, &asks.another(&chat), &["echo x > made.txt"], &no(&db));
    assert!(!seen.ran && seen.cards.len() == 1);
    // Explicit Smart keeps running Smart steps, and a measured judge clears the missing-judge note.
    asks.f.db.project_access = Access::Smart;
    eva_judge::made_up::measured(&asks.f.db.data_dir(), "seed.py");
    assert_eq!(crate::second_look::at_start(&cfg, &asks.f.db, &eva_judge::Working::default()), None);
    let db = asks.f.db.clone();
    let seen = asks.turn(&db, &asks.another(&chat), &["echo x > made.txt"], &no(&db));
    assert!(seen.ran && seen.cards.is_empty());
}

/// A judge that would say yes, "Accept edits" and "Allow everything" are for messages from here.
#[test]
fn a_message_from_another_computer_asks_and_no_judge_answers_it() {
    let mut asks = Asks::new();
    eva_judge::made_up::judge(&asks.f.db.data_dir(), "seed.py");
    let chat = asks.chat();
    asks.f.db.from_afar = true;
    for access in [Access::Smart, Access::Usual, Access::Edits] {
        asks.f.db.project_access = access;
        let db = asks.f.db.clone();
        let no = |cfg: &EvaConfig, id: &str| {
            let who = Decider { actor: "owner".into(), via: "test".into() };
            crate::approvals_exec::decide(cfg, &db, id, false, None, &who, None).unwrap();
        };
        let seen = asks.turn(&db, &asks.another(&chat), &["touch made.txt"], &no);
        assert!(!seen.ran && seen.cards.len() == 1, "{:?}", seen.cards);
    }
    assert!(eva_judge::Judge::new(&asks.f.db.data_dir(), Default::default, Arc::new(eva_judge::Http::default())).last(9).is_empty());
}

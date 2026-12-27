//! Replaying a chat with a stopped turn from the database restores the stopped mark,
//! classic history includes it, and page / transcript / own-words readers hide it.
use super::*;

fn temp_db() -> (tempfile::TempDir, EvaDb) {
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    (dir, db)
}

#[test]
fn replaying_a_stopped_turn_from_the_database_marks_it_before_the_next_message() {
    let (dir, db) = temp_db();
    let sessions_dir = dir.path().join("sessions");
    let project = dir.path().join("demo-repo");
    std::fs::create_dir_all(&project).unwrap();

    // Case 1: stopped mid-answer.
    let q1 = db.append_message_in_thread("eva", "t1", "user", "", "Write 1,500 words about pears").unwrap();
    db.open_conn()
        .unwrap()
        .execute("UPDATE messages SET turn_outcome='stopped' WHERE id=?1", rusqlite::params![q1.id])
        .unwrap();
    db.append_message_in_thread("eva", "t1", "assistant", "demo", "Pears are a fruit.").unwrap();

    let earlier = db.turn_history("eva", "t1", "Make a small file", 200, false).unwrap();
    let session = open_or_replay_session(&db, &sessions_dir, "s-mid", &project, "sys", &earlier).unwrap();
    assert!(session.messages().last().is_some_and(eva_harness::Message::is_stopped_note));

    // Classic history (agent.rs / db.turn_history) also has the mark right after the partial answer.
    let classic = EvaDb::history_for_model(&earlier);
    assert_eq!(
        classic,
        vec![
            ("user".into(), "Write 1,500 words about pears".into()),
            ("assistant".into(), "Pears are a fruit.".into()),
            ("user".into(), eva_turns::TURN_STOPPED_BY_PERSON.into()),
        ]
    );

    // Case 2: stopped before any assistant text.
    let q2 = db.append_message_in_thread("eva", "t2", "user", "", "Write 1,500 words about pears").unwrap();
    db.open_conn()
        .unwrap()
        .execute("UPDATE messages SET turn_outcome='stopped' WHERE id=?1", rusqlite::params![q2.id])
        .unwrap();
    let earlier2 = db.turn_history("eva", "t2", "Make a small file", 200, false).unwrap();
    let session2 = open_or_replay_session(&db, &sessions_dir, "s-empty", &project, "sys", &earlier2).unwrap();
    assert_eq!(session2.messages().len(), 3); // system, user, stopped mark
    assert!(session2.messages()[2].is_stopped_note());
    let classic2 = EvaDb::history_for_model(&earlier2);
    assert_eq!(
        classic2,
        vec![
            ("user".into(), "Write 1,500 words about pears".into()),
            ("user".into(), eva_turns::TURN_STOPPED_BY_PERSON.into()),
        ]
    );

    // Case 3: time_limit notice is not a person stop, so replay adds no mark.
    let q3 = db.append_message_in_thread("eva", "t3", "user", "", "Long task").unwrap();
    db.open_conn()
        .unwrap()
        .execute("UPDATE messages SET turn_outcome='stopped' WHERE id=?1", rusqlite::params![q3.id])
        .unwrap();
    db.append_message_with_meta(
        "eva",
        "t3",
        "assistant",
        "demo",
        "Partial.",
        &[MessageNotice::new("time_limit", "Timed out")],
        &[],
        0,
    )
    .unwrap();
    let earlier3 = db.turn_history("eva", "t3", "Next", 200, false).unwrap();
    let session3 = open_or_replay_session(&db, &sessions_dir, "s-time", &project, "sys", &earlier3).unwrap();
    assert!(session3.messages().iter().all(|m| !m.is_stopped_note()));
    assert!(EvaDb::history_for_model(&earlier3).iter().all(|(_, text)| text != eva_turns::TURN_STOPPED_BY_PERSON));
}

#[test]
fn stopped_mark_is_not_counted_as_own_words_and_steer_cancel_does_not_mark() {
    let (_, db) = temp_db();
    assert_eq!(crate::second_look::own_words(eva_turns::TURN_STOPPED_BY_PERSON), None);
    assert_eq!(eva_turns::typed(&eva_harness::Message::user(eva_turns::TURN_STOPPED_BY_PERSON)), None);

    let rec_stop = crate::activity::TurnRecorder::start(&db, "eva", "th-person", Box::new(|_| {}));
    crate::activity::cancel_thread("eva", "th-person");
    assert!(rec_stop.cancel().is_stopped() && rec_stop.cancel().is_by_person());

    let rec_steer = crate::activity::TurnRecorder::start(&db, "eva", "th-steer", Box::new(|_| {}));
    crate::activity::cancel_thread_for_steer("eva", "th-steer");
    assert!(rec_steer.cancel().is_stopped() && !rec_steer.cancel().is_by_person());
}

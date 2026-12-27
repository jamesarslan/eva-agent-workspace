use super::*;
use crate::front::folder::acts::ROUNDS;

fn make_session(dir: &Path, id: &str, workspace: &Path) -> Session {
    Session::create_in(dir, id, workspace.to_string_lossy()).unwrap()
}

#[test]
fn round_trip_save_load_overwrite_and_clear_with_private_permissions() {
    let tmp = tempfile::tempdir().unwrap();
    let sessions = tmp.path().join("sessions");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&sessions).unwrap();
    fs::create_dir_all(&repo).unwrap();

    let mut session = make_session(&sessions, "ws_roundtrip", &repo);
    assert_eq!(next_turn_number(&session), 1);
    session.append_message(Said::user(Goal::start_text("finish unit tests"))).unwrap();
    session.append_message(Said::assistant("Working.", None, Vec::new())).unwrap();
    assert_eq!(next_turn_number(&session), 2);

    let record = SavedGoal {
        version: SCHEMA_VERSION,
        session_id: "ws_roundtrip".into(),
        text: "finish unit tests".into(),
        rounds: 3,
        first_turn: 1,
    };
    save(&session, &record).unwrap();

    let path = sidecar_path(session.path());
    assert!(path.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::symlink_metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "goal sidecar must be owner-only 0600");
    }
    // Atomic same-dir write must leave no `.goal.*.tmp` files behind.
    let leftovers: Vec<_> = fs::read_dir(&sessions)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "unexpected temp files: {leftovers:?}");

    assert_eq!(load_for_session(&session, &repo, ROUNDS), Some(record.clone()));

    let changed = SavedGoal { text: "different goal".into(), ..record.clone() };
    save(&session, &changed).unwrap();
    assert_eq!(load_for_session(&session, &repo, ROUNDS), None);

    // Atomic overwrite updates rounds cleanly.
    let updated = SavedGoal { rounds: 7, ..record };
    save(&session, &updated).unwrap();
    assert_eq!(load_for_session(&session, &repo, ROUNDS), Some(updated));

    let mut resumed = make_session(&sessions, "ws_resumed", &repo);
    resumed.append_message(Said::user(Goal::resume_text("finish unit tests"))).unwrap();
    let wanted = SavedGoal { session_id: "ws_resumed".into(), ..changed };
    save(&resumed, &wanted).unwrap();
    assert!(load_for_session(&resumed, &repo, ROUNDS).is_none());
    let wanted = SavedGoal { text: "finish unit tests".into(), ..wanted };
    save(&resumed, &wanted).unwrap();
    assert_eq!(load_for_session(&resumed, &repo, ROUNDS), Some(wanted));

    // Clear deletes the sidecar and is idempotent.
    clear(session.path()).unwrap();
    assert!(!path.exists());
    clear(session.path()).unwrap();
    assert_eq!(load_for_session(&session, &repo, ROUNDS), None);
}

#[test]
fn rejects_legacy_malformed_unknown_fields_oversized_and_stale_records() {
    let tmp = tempfile::tempdir().unwrap();
    let sessions = tmp.path().join("sessions");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&sessions).unwrap();
    fs::create_dir_all(&repo).unwrap();

    let mut session = make_session(&sessions, "ws_check", &repo);
    session.append_message(Said::user(Goal::start_text("go"))).unwrap();
    session.append_message(Said::assistant("Reply 1", None, Vec::new())).unwrap();
    session
        .append_message(Said::user(format!("{} Automatic step", eva_harness::FROM_EVA)))
        .unwrap();
    session.append_message(Said::assistant("Reply 2", None, Vec::new())).unwrap();

    let path = sidecar_path(session.path());
    let bad_payloads = [
        // Empty / malformed JSON.
        String::new(),
        "{not json".into(),
        // Legacy record without version.
        r#"{"session_id":"ws_check","text":"go","rounds":0,"first_turn":1}"#.into(),
        // Unsupported schema versions.
        r#"{"version":0,"session_id":"ws_check","text":"go","rounds":0,"first_turn":1}"#.into(),
        r#"{"version":2,"session_id":"ws_check","text":"go","rounds":0,"first_turn":1}"#.into(),
        // Injected active flag must never be accepted.
        r#"{"version":1,"session_id":"ws_check","text":"go","rounds":0,"first_turn":1,"active":true}"#.into(),
        // Empty goal text.
        r#"{"version":1,"session_id":"ws_check","text":"   ","rounds":0,"first_turn":1}"#.into(),
        // Wrong session ID.
        r#"{"version":1,"session_id":"ws_other","text":"go","rounds":0,"first_turn":1}"#.into(),
        // Rounds beyond limit.
        r#"{"version":1,"session_id":"ws_check","text":"go","rounds":51,"first_turn":1}"#.into(),
        // Invalid / stale first_turn: 0, beyond transcript, or pointing at FROM_EVA turn 2.
        r#"{"version":1,"session_id":"ws_check","text":"go","rounds":0,"first_turn":0}"#.into(),
        r#"{"version":1,"session_id":"ws_check","text":"go","rounds":0,"first_turn":2}"#.into(),
        r#"{"version":1,"session_id":"ws_check","text":"go","rounds":0,"first_turn":9}"#.into(),
        // Oversized file (> MAX_SIDECAR_BYTES).
        format!(
            r#"{{"version":1,"session_id":"ws_check","text":"{}","rounds":0,"first_turn":1}}"#,
            "a".repeat(MAX_SIDECAR_BYTES as usize + 1024)
        ),
    ];

    for (idx, payload) in bad_payloads.iter().enumerate() {
        fs::write(&path, payload).unwrap();
        assert_eq!(
            load_for_session(&session, &repo, ROUNDS),
            None,
            "case {idx} must be ignored as inactive"
        );
    }

    // Valid record on an empty session (no turns yet) is stale and rejected.
    let empty = make_session(&sessions, "ws_empty", &repo);
    let stale = SavedGoal {
        version: SCHEMA_VERSION,
        session_id: "ws_empty".into(),
        text: "never ran".into(),
        rounds: 0,
        first_turn: 1,
    };
    save(&empty, &stale).unwrap();
    assert_eq!(load_for_session(&empty, &repo, ROUNDS), None);
}

#[test]
fn rejects_changed_missing_or_unset_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let sessions = tmp.path().join("sessions");
    let repo_a = tmp.path().join("repo-a");
    let repo_b = tmp.path().join("repo-b");
    fs::create_dir_all(&sessions).unwrap();
    fs::create_dir_all(&repo_a).unwrap();
    fs::create_dir_all(&repo_b).unwrap();

    let mut session = make_session(&sessions, "ws_ws", &repo_a);
    session.append_message(Said::user(Goal::start_text("keep local"))).unwrap();
    let record = SavedGoal {
        version: SCHEMA_VERSION,
        session_id: "ws_ws".into(),
        text: "keep local".into(),
        rounds: 1,
        first_turn: 1,
    };
    save(&session, &record).unwrap();

    // Matching existing workspace restores.
    assert_eq!(load_for_session(&session, &repo_a, ROUNDS), Some(record.clone()));
    // Different workspace never inherits.
    assert_eq!(load_for_session(&session, &repo_b, ROUNDS), None);
    // Deleted/missing workspace never inherits.
    fs::remove_dir_all(&repo_a).unwrap();
    assert_eq!(load_for_session(&session, &repo_a, ROUNDS), None);

    // Session with no recorded workspace never inherits.
    let mut no_ws = Session::create(&sessions, "ws_nows").unwrap();
    no_ws.append_message(Said::user(Goal::start_text("keep local"))).unwrap();
    let no_ws_rec = SavedGoal {
        session_id: "ws_nows".into(),
        ..record
    };
    save(&no_ws, &no_ws_rec).unwrap();
    assert_eq!(load_for_session(&no_ws, &repo_b, ROUNDS), None);
}

#[test]
fn refuses_symlinks_hardlinks_and_non_regular_files() {

    let tmp = tempfile::tempdir().unwrap();
    let sessions = tmp.path().join("sessions");
    let repo = tmp.path().join("demo-repo");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&sessions).unwrap();
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&outside).unwrap();

    let mut session = make_session(&sessions, "ws_links", &repo);
    session.append_message(Said::user(Goal::start_text("check links"))).unwrap();
    let valid = SavedGoal {
        version: SCHEMA_VERSION,
        session_id: "ws_links".into(),
        text: "check links".into(),
        rounds: 0,
        first_turn: 1,
    };
    let valid_json = serde_json::to_vec(&valid).unwrap();
    let target = outside.join("victim.json");
    fs::write(&target, &valid_json).unwrap();
    let sidecar = sidecar_path(session.path());

    // 1. Symlink at sidecar path: refused on read, write, and clear without touching target.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&target, &sidecar).unwrap();
        assert_eq!(load_for_session(&session, &repo, ROUNDS), None);
        assert!(save(&session, &valid).is_err());
        assert!(clear(session.path()).is_err());
        assert_eq!(fs::read(&target).unwrap(), valid_json);
        fs::remove_file(&sidecar).unwrap();
    }

    // 2. Hard link at sidecar path: refused on read, write, and clear without touching target.
    fs::hard_link(&target, &sidecar).unwrap();
    assert_eq!(load_for_session(&session, &repo, ROUNDS), None);
    assert!(save(&session, &valid).is_err());
    assert!(clear(session.path()).is_err());
    assert_eq!(fs::read(&target).unwrap(), valid_json);
    fs::remove_file(&sidecar).unwrap();

    // 3. Directory at sidecar path: refused on read, write, and clear.
    fs::create_dir(&sidecar).unwrap();
    assert_eq!(load_for_session(&session, &repo, ROUNDS), None);
    assert!(save(&session, &valid).is_err());
    assert!(clear(session.path()).is_err());
    assert!(sidecar.is_dir());
}

#[test]
fn beside_registration_counts_and_cleans_up_goal_sidecar() {
    let tmp = tempfile::tempdir().unwrap();
    let sessions = tmp.path().join("sessions");
    let repo = tmp.path().join("demo-repo");
    fs::create_dir_all(&sessions).unwrap();
    fs::create_dir_all(&repo).unwrap();

    let mut session = make_session(&sessions, "ws_beside", &repo);
    session.append_message(Said::user(Goal::start_text("count me"))).unwrap();
    let before_size = eva_harness::session_size(session.path());
    let record = SavedGoal {
        version: SCHEMA_VERSION,
        session_id: "ws_beside".into(),
        text: "count me".into(),
        rounds: 2,
        first_turn: 1,
    };
    save(&session, &record).unwrap();
    let sidecar = sidecar_path(session.path());
    let sidecar_len = fs::metadata(&sidecar).unwrap().len();
    assert_eq!(eva_harness::session_size(session.path()), before_size + sidecar_len);

    eva_harness::delete_session_file(session.path()).unwrap();
    assert!(!session.path().exists());
    assert!(!sidecar.exists());
}

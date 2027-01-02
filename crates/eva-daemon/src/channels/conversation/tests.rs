use super::*;
use crate::{projects, tests::offline_state};

pub(in crate::channels) fn project(db: &EvaDb, folder: &std::path::Path, name: &str) -> String {
    std::fs::create_dir_all(folder).unwrap();
    let path = projects::canonicalize_clean(folder).unwrap();
    match projects::add_project(db, &path, Some(name)).unwrap() {
        projects::AddOutcome::Added(p) => p.id,
        _ => panic!("expected a new project"),
    }
}

fn answer(st: &AppState, l: &Link, text: &str) -> String {
    if let Some(note) = phone_notes::command(&st.db, l, text) {
        return note.unwrap();
    }
    let result = command(st, l, text, false).unwrap();
    match result {
        Action::Answer(s) => s,
        _ => panic!("unexpected model call"),
    }
}

fn link() -> Link {
    Link {
        id: Uuid::new_v4().simple().to_string(),
        kind: Kind::Telegram,
        label: "Private".into(),
        remote_id: "1".into(),
        bot_name: "ExampleBot".into(),
        project_ids: vec![],
        show_progress: false,
        scope_revision: 0,
        created: Utc::now().timestamp(),
        peer: "123".into(),
        existing: false,
    }
}

#[test]
fn linked_people_keep_their_own_notes_and_cannot_switch_into_work() {
    let tmp = tempfile::tempdir().unwrap();
    let st = offline_state(tmp.path());
    let mut first = link();
    first.id = "linked-first".into();
    first.kind = Kind::Whatsapp;
    let mut second = first.clone();
    second.id = "linked-second".into();
    assert!(!answer(&st, &first, "/agents").contains("scout"));
    for attempt in ["/agent scout", "/workspace demo", "/projects", "/watch"] {
        assert!(command(&st, &first, attempt, false).is_err());
    }
    answer(&st, &first, "/remember I prefer tea");
    answer(&st, &second, "Remember that I prefer coffee");
    answer(&st, &first, "/new");
    let chat = Chat::current(&st.db, &first.id).unwrap().unwrap();
    assert_eq!(phone_notes::for_thread(&st.db, &chat.thread, &first.id).unwrap(), [(1, "I prefer tea".to_owned())]);
    assert!(phone_notes::for_thread(&st.db, &chat.thread, &second.id).is_err());
    answer(&st, &first, "/new");
    assert!(phone_notes::for_thread(&st.db, &chat.thread, &first.id).is_err());
    assert!(command(&st, &second, "/switch 1", false).is_err());
    assert!(!answer(&st, &second, "/memory").contains("tea"));
    answer(&st, &first, "/forget 1");
    assert!(!answer(&st, &first, "/memory").contains("tea"));
    assert!(answer(&st, &second, "/memory").contains("coffee"));
}

#[test]
fn a_newly_private_phone_note_stays_out_of_the_model_and_the_memory_list() {
    let tmp = tempfile::tempdir().unwrap();
    let st = offline_state(tmp.path());
    let mut sender = link();
    sender.id = "linked-person".into();
    sender.kind = Kind::Whatsapp;
    answer(&st, &sender, "/new");
    answer(&st, &sender, "/remember sample-opaque-value");
    let chat = Chat::current(&st.db, &sender.id).unwrap().unwrap();
    std::fs::write(st.db.data_dir().join("secrets.env"), "DEMO_KEY=sample-opaque-value").unwrap();
    let shown = answer(&st, &sender, "/memory");
    assert!(shown.contains("1. [Hidden") && !shown.contains("sample-opaque-value"));
    let notes = phone_notes::for_thread(&st.db, &chat.thread, &sender.id).unwrap();
    assert!(notes.iter().all(|(_, text)| !text.contains("sample-opaque-value")));
    answer(&st, &sender, "/forget 1");
    assert!(phone_notes::for_thread(&st.db, &chat.thread, &sender.id).unwrap().is_empty());
    assert!(phone_notes::command(&st.db, &sender, "/remember sample-opaque-value").unwrap().is_err());
}

#[tokio::test]
async fn slash_commands_keep_stable_numbers_and_never_switch_between_connections() {
    let tmp = tempfile::tempdir().unwrap();
    let st = offline_state(&tmp.path().join("profile"));
    let orbit = project(&st.db, &tmp.path().join("demo"), "Orbit");
    let hidden = project(&st.db, &tmp.path().join("old"), "Archived");
    let mut l = link();
    l.project_ids = vec![orbit.clone()];
    let other = link();
    let listed = answer(&st, &l, "/projects");
    assert!(listed.contains("Orbit") && !listed.contains("Archived") && !listed.contains(&orbit));
    assert!(answer(&st, &l, "/where").contains("No project"));
    assert!(answer(&st, &l, "/agents").contains("/agent scout"));
    assert!(answer(&st, &l, "/agent@examplebot scout").contains("#1 · Scout"));
    assert!(answer(&st, &l, "/workspace orbit").contains("#2 · Scout · Orbit"));
    let first = Chat::current(&st.db, &l.id).unwrap().unwrap();
    let first_thread = first.thread.clone();
    assert_eq!(first.project, orbit);
    assert!(answer(&st, &l, "/new").contains("#3 · Scout · Orbit"));
    assert_ne!(
        Chat::current(&st.db, &l.id).unwrap().unwrap().thread,
        first_thread
    );
    assert!(answer(&st, &l, "/switch 2").contains("#2 · Scout · Orbit"));
    let selected = Chat::current(&st.db, &l.id).unwrap().unwrap();
    assert_eq!(selected.thread, first_thread);
    assert!(answer(&st, &other, "/chats").starts_with("No chats"));
    assert!(command(&st, &other, "/switch 2", false).is_err());
    assert!(answer(&st, &other, "/new").contains("#1 · Eva"));
    let normal = st.db.create_thread("eva", "Local only").unwrap();
    assert!(!answer(&st, &l, "/chats").contains(&normal.id));
    assert!(!answer(&st, &l, "/chats").contains("Local only"));
    for input in [
        "/project Archived",
        "/project ../old",
        "/agent nope",
        "/switch 0",
        "/switch 99",
        "/agent@AnotherBot scout",
        "/level turbo",
        "/desktop",
        "/approve",
        "/approve all",
        "/work",
        "/start command",
        "/omp do something",
        "/new go",
    ] {
        assert!(command(&st, &l, input, false).is_err(), "{input}");
    }
    assert!(command(&st, &l, "/new", true).is_err());
    assert!(command(&st, &l, "/project none", true).is_err());
    assert!(command(&st, &l, "ordinary question", true).is_err());
    assert!(matches!(
        command(&st, &l, "ordinary question", false),
        Ok(Action::Ask(_))
    ));
    assert_eq!(
        Chat::current(&st.db, &l.id).unwrap().unwrap().thread,
        first_thread
    );
    let st2 = offline_state(&tmp.path().join("profile"));
    assert_eq!(
        Chat::current(&st2.db, &l.id).unwrap().unwrap().thread,
        first_thread
    );
    projects::set_thread_project(&st.db, &first_thread, Some(&hidden)).unwrap();
    assert!(command(&st2, &l, "/where", false).is_err());
    assert!(command(&st2, &l, "what files", false).is_err());
    assert!(!answer(&st2, &l, "/chats").contains("Archived"));
    assert!(answer(&st2, &l, "/new").contains("No project"));
    assert_eq!(
        st.db
            .list_messages_for_thread("scout", &first_thread, 20)
            .unwrap()
            .len(),
        0
    );
}

#[tokio::test]
async fn missing_renamed_hidden_or_unlinked_folders_are_never_silently_substituted() {
    let tmp = tempfile::tempdir().unwrap();
    let st = offline_state(&tmp.path().join("profile"));
    let mut l = link();
    let f = tmp.path().join("project");
    let id = project(&st.db, &f, "Sample");
    l.project_ids.push(id.clone());
    answer(&st, &l, "/project sample");
    let chat = Chat::current(&st.db, &l.id).unwrap().unwrap();
    projects::update_project(&st.db, &id, Some("Second"), None).unwrap();
    assert!(answer(&st, &l, "/where").contains("Second"));
    assert!(command(&st, &l, "/project Sample", false).is_err());
    projects::update_project(&st.db, &id, None, Some(false)).unwrap();
    assert!(command(&st, &l, "Send", false).is_err());
    projects::update_project(&st.db, &id, None, Some(true)).unwrap();
    let route = crate::chat_route::channel(&st, ChatEngine::Harness, &id)
        .await
        .unwrap();
    projects::set_thread_project(&st.db, &chat.thread, None).unwrap();
    assert!(st
        .db
        .claim_turn(
            "eva",
            &chat.thread,
            "test",
            "no",
            Some(0),
            ChatEngine::Harness,
            Some(&route)
        )
        .is_err());
    answer(&st, &l, "/project Second");
    std::fs::remove_dir(&f).unwrap();
    assert!(command(&st, &l, "message", false).is_err());
    assert!(command(&st, &l, "/project Second", false).is_err());
    assert!(answer(&st, &l, "/project none").contains("No project"));
}

#[tokio::test]
async fn template_text_or_unrecognized_slash_input_cannot_run_tools_or_raise_permissions() {
    let tmp = tempfile::tempdir().unwrap();
    let mut st = offline_state(&tmp.path().join("p"));
    let l = link();
    for input in [
        "/command",
        "/run example",
        "/approve a",
        "/bash",
        "/template finance",
        "/apps",
        "/desktop",
        "/set on",
        "/allow all",
        "/level turbo",
    ] {
        assert!(command(&st, &l, input, false).is_err());
    }
    for engine in [
        ChatEngine::Freehand,
        ChatEngine::Codex,
        ChatEngine::Claude,
        ChatEngine::Agy,
    ] {
        let cfg = Arc::make_mut(&mut st.cfg);
        cfg.chat_engine = engine;
        cfg.agents.clear();
        assert!(command(&st, &l, "Say hello", false).is_err(), "{engine:?}");
        assert!(crate::chat_route::channel(&st, engine, "").await.is_err());
    }
    assert!(Chat::current(&st.db, &l.id).unwrap().is_none());
}

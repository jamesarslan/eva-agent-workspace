//! The histories are made up. What finds them on the disk is tested in eva-sessions.
use super::super::super::test_kit::eva;
use super::*;
use eva_sessions::{Part, SessionSummary, StoreKind, Turn};
use serde_json::{json, Value};

/// No home and no folders, so nothing of this computer is read.
struct Nowhere;

impl Env for Nowhere {
    fn home_dir(&self) -> Option<std::path::PathBuf> {
        None
    }
    fn data_dir(&self) -> Option<std::path::PathBuf> {
        None
    }
    fn var(&self, _: &str) -> Option<String> {
        None
    }
}

fn row(id: &str, harness: &str, store: StoreKind, running: bool) -> eva_sessions::Found {
    let session = SessionSummary {
        id: id.into(),
        harness: harness.into(),
        store,
        home: "/home/user/.omp/agent".into(),
        session: format!("inner-{id}"),
        title: format!("Title of {id}"),
        date: String::new(),
        updated: "2026-01-02T03:04:05.000Z".into(),
        path: format!("/home/user/.omp/agent/sessions/-demo/{id}.jsonl"),
        command: "omp --resume".into(),
    };
    eva_sessions::Found { session, folder: "/home/user/work/demo-repo/".into(), running }
}

#[tokio::test]
async fn a_page_of_sessions_has_no_paths_and_offers_only_what_can_go_on() {
    let (dir, st) = eva();
    let folder = dir.path().join("demo-repo");
    std::fs::create_dir(&folder).unwrap();
    let here = |found: eva_sessions::Found| eva_sessions::Found { folder: folder.display().to_string(), ..found };
    let mut without_id = here(row("six", "OMP", StoreKind::Account, false));
    without_id.session.session.clear();
    let rows = vec![
        here(row("one", "OMP", StoreKind::Account, false)),
        here(row("two", "OMP", StoreKind::Account, true)),
        here(row("three", "Codex", StoreKind::Workbench, false)),
        here(row("four", "Pi", StoreKind::Account, false)),
        row("five", "OMP", StoreKind::Account, false),
        without_id,
    ];
    let page = sessions(&st.db, eva_sessions::Page { sessions: rows, next: Some("six".into()) });
    let can: Vec<_> = page.sessions.iter().map(|s| (s.id.as_str(), s.running, s.can_continue)).collect();
    assert_eq!(can, [
        ("one", false, true), ("two", true, false), ("three", false, false), ("four", false, false), ("five", false, false), ("six", false, false),
    ]);
    assert!(page.sessions.iter().all(|s| s.project == "demo-repo"));
    assert_eq!(page.next.as_deref(), Some("six"));

    let ask = Look::SessionsFind { harness: None, words: None, project: None, before: None, limit: 50 };
    let sent = json!(Found::Sessions(page).fit());
    assert!(ask.read(sent.clone()).is_some(), "another Eva accepts this answer");
    for private in ["/home", "inner-", "--resume", &dir.path().display().to_string()] {
        assert!(!sent.to_string().contains(private), "{private}");
    }
}

#[tokio::test]
async fn turns_keep_their_place_and_lose_known_keys() {
    let (_dir, st) = eva();
    let key = ["sk", "or", "v1", &"fixture".repeat(4)].join("-");
    st.db.secrets_vault.obfuscate_text(&format!("api_key={key}"), false);
    let turn = |speaker, text: String| Turn { speaker, text, timestamp: "2026-01-02T03:04:05Z".into() };
    let turns = vec![turn(TurnSpeaker::User, format!("Use {key} here.")), turn(TurnSpeaker::Tool, "Done".into())];
    let part = history(&st.db, Part { turns, first: 7 });
    assert!(part.more);
    assert_eq!(part.turns.iter().map(|t| (t.number, t.who)).collect::<Vec<_>>(), [(7, Who::User), (8, Who::Tool)]);
    assert_eq!(part.turns[0].text, "Use (hidden key) here.");
    let whole = history(&st.db, Part { turns: Vec::new(), first: 0 });
    assert!(!whole.more && whole.turns.is_empty());
}

#[tokio::test]
async fn a_session_that_is_not_there_is_gone_and_a_list_can_be_empty() {
    let (_dir, st) = eva();
    let ask = Look::SessionHistory { id: "missing".into(), before: Some(u64::MAX), limit: 40 };
    assert_eq!(earlier(&st.db, &Nowhere, ask), Err(No::Gone));
    let all = Look::SessionsFind { harness: None, words: None, project: None, before: None, limit: 50 };
    assert_eq!(earlier(&st.db, &Nowhere, all), Ok(Found::Sessions(Sessions::default())));
    assert_eq!(no(&SessionError::Io("disk".into())), No::Failed);
}

#[tokio::test]
async fn a_terminal_that_ended_is_gone_and_not_unknown() {
    let (_dir, st) = eva();
    assert_eq!(answer(&st.cfg, &st.db, Look::ScreenText { id: "0123456789abcdef".into() }).await, Err(No::Gone));
}

/// The programs of eva-sessions are not here, so their page is made up.
#[tokio::test]
async fn ended_sessions_of_eva_herself_stand_between_the_others() {
    let (_dir, st) = eva();
    let add = |id: &str, title: &str, folder: &str, status: &str, minute: u32| {
        let at = format!("2026-01-02T03:{minute:02}:05Z");
        let sql = "INSERT INTO work_sessions (id, title, cwd, harness, status, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)";
        let harness = if id == "ws_omp" { "omp" } else { "eva" };
        st.db.open_conn().unwrap().execute(sql, [id, title, folder, harness, status, &at]).unwrap();
    };
    add("ws_a", "Tidy the notes", "/home/user/demo-repo", "ended", 9);
    add("ws_b", "Look at the orders", "/home/user/shop/", "interrupted", 7);
    add("ws_c", "Tidy the shop", "/home/user/shop", "ended", 5);
    add("ws_open", "Works now", "/home/user/shop", "idle", 8);
    add("ws_omp", "Listed by its program", "/home/user/shop", "ended", 8);

    let find = |ask: Value| {
        let mut all = json!({"do": "sessions_find", "harness": null, "words": null, "project": null, "before": null, "limit": 2});
        all.as_object_mut().unwrap().extend(ask.as_object().unwrap().clone());
        match earlier(&st.db, &Nowhere, serde_json::from_value(all).unwrap()) {
            Ok(Found::Sessions(found)) => (found.sessions.iter().map(|s| s.id.clone()).collect::<Vec<_>>().join(" "), found.next),
            other => panic!("{other:?}"),
        }
    };
    let (first, next) = find(json!({}));
    assert_eq!(first, "ws_a ws_b");
    assert_eq!(find(json!({"before": next.unwrap()})), ("ws_c".into(), None));
    assert_eq!(find(json!({"before": "broken"})).0, "");
    assert_eq!(find(json!({"words": "shop TIDY"})).0, "ws_c");
    assert_eq!(find(json!({"project": "shop"})).0, "ws_b ws_c");
    assert_eq!((find(json!({"harness": "Eva Native", "words": "tidy"})).0, find(json!({"harness": "OMP"})).0), ("ws_a ws_c".into(), String::new()));

    let one = |id: &str, minute: u32| {
        let mut found = row(id, "OMP", StoreKind::Account, false);
        found.session.updated = format!("2026-01-02T03:{minute:02}:05.000Z");
        found
    };
    let page = sessions(&st.db, eva_sessions::Page { sessions: vec![one("n1", 8), one("n2", 6)], next: None });
    let own = own::sessions(&st.db, &Find { limit: 4, ..Find::default() }).unwrap();
    assert_eq!(own.iter().map(|s| (s.harness.as_str(), s.can_continue)).collect::<Vec<_>>(), [("Eva Native", false), ("Eva Native", true), ("Eva Native", false)]);
    let both = own::together(page, own, 4);
    assert_eq!(both.sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["ws_a", "n1", "ws_b", "n2"]);
    let next = both.next.clone().unwrap();
    assert_eq!(find(json!({"before": next})).0, "ws_c", "nothing is left out or comes twice");
    let ask = Look::SessionsFind { harness: None, words: None, project: None, before: None, limit: 4 };
    assert!(ask.read(json!(Found::Sessions(both).fit())).is_some(), "another Eva accepts this answer");
}

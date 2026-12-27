use super::*;

fn search(db: &EvaDb, asked: &str) -> Result<Found, String> {
    super::search(db, asked, Instant::now() + Duration::from_secs(60), &AtomicBool::new(false))
}

use rusqlite::params;
use serde_json::Value;

struct Fixture(EvaDb);

impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("eva-find-{}", uuid::Uuid::new_v4()));
        Self(EvaDb::open(dir.join("eva.db")).unwrap())
    }

    fn project(&self, id: &str, name: &str, shown: bool) {
        let folder = self.0.data_dir().join(id);
        let conn = self.0.open_conn().unwrap();
        conn.execute(
            "INSERT INTO projects (id, name, folder, shown, created_at) VALUES (?1, ?2, ?3, ?4, '2026-01-01T00:00:00Z')",
            params![id, name, folder.to_string_lossy().as_ref(), i64::from(shown)],
        )
        .unwrap();
    }

    fn thread(&self, dot: &str, title: &str, project_id: Option<&str>, updated_at: &str) -> String {
        let t = self.0.create_thread_in_project(dot, title, project_id).unwrap();
        let conn = self.0.open_conn().unwrap();
        conn.execute("UPDATE threads SET updated_at = ?2 WHERE id = ?1", params![&t.id, updated_at]).unwrap();
        t.id
    }

    fn say(&self, dot: &str, thread: &str, sender: &str, content: &str, created_at: &str) -> i64 {
        let conn = self.0.open_conn().unwrap();
        conn.execute(
            "INSERT INTO messages (dot_id, thread_id, sender, model_used, content, created_at)
             VALUES (?1, ?2, ?3, '', ?4, ?5)",
            params![dot, thread, sender, content, created_at],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn session(
        &self,
        id: &str,
        title: &str,
        project_id: Option<&str>,
        project_name: &str,
        harness: &str,
        archived: bool,
        updated_at: &str,
    ) {
        let conn = self.0.open_conn().unwrap();
        conn.execute(
            "INSERT INTO work_sessions
                (id, project_id, project_name, cwd, harness, status, title, archived, created_at, updated_at)
             VALUES (?1, ?2, ?3, '/home/user/demo-repo', ?4, 'ended', ?5, ?6, ?7, ?7)",
            params![id, project_id, project_name, harness, title, i64::from(archived), updated_at],
        )
        .unwrap();
    }

    fn event(&self, session_id: &str, seq: i64, kind: &str, payload: Value, created_at: &str) {
        let conn = self.0.open_conn().unwrap();
        conn.execute(
            "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![session_id, seq, kind, payload.to_string(), created_at],
        )
        .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.data_dir());
    }
}

#[test]
fn copied_id_finds_the_chat_first_and_obeys_the_same_visibility_as_a_title() {
    let f = Fixture::new();
    let now = "2026-06-01T10:00:00Z";
    let saved = f.thread("eva", "Notes", None, now);
    f.thread("eva", &format!("See {saved}"), None, "2026-06-02T10:00:00Z");
    f.project("hidden", "Hidden", false);
    let hidden = f.thread("eva", "Not shown", Some("hidden"), now);
    let disabled = f.thread("forge", "Disabled", None, now);
    let deleted = f.thread("eva", "Removed", None, now);
    let conn = f.0.open_conn().unwrap();
    conn.execute("UPDATE threads SET archived_at = ?2 WHERE id = ?1", params![saved, now]).unwrap();
    conn.execute("UPDATE threads SET deleted_at = ?2 WHERE id = ?1", params![deleted, now]).unwrap();
    conn.execute("UPDATE dots SET enabled = 0 WHERE id = 'forge'", []).unwrap();
    let hits = search(&f.0, &saved).unwrap().found;
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].id, saved);
    assert!(hits[0].archived);
    for unseen in [hidden, disabled, deleted] {
        assert!(search(&f.0, &unseen).unwrap().found.is_empty());
    }
}

#[test]
fn finds_word_in_another_enabled_agent_and_earlier_messages_but_not_disabled() {
    let f = Fixture::new();
    // Without pre-thread messages, no phantom "Earlier messages" entries appear.
    assert!(search(&f.0, "messages").unwrap().found.is_empty());
    assert!(search(&f.0, "earlier").unwrap().found.is_empty());
    let scout_chat = f.thread("scout", "Field notes", None, "2026-06-01T10:00:00Z");
    let scout_msg = f.say("scout", &scout_chat, "assistant", "Found lantern in the shed.", "2026-06-01T10:05:00Z");
    let earlier_msg = f.say("eva", "", "user", "Carry the lantern upstairs.", "2026-06-01T09:00:00Z");
    // What Eva notes for herself is not looked through.
    f.say("eva", &scout_chat, "system", "System lantern notice", "2026-06-01T11:00:00Z");

    // Disable forge and put a matching message under it.
    let forge_chat = f.thread("forge", "Disabled agent chat", None, "2026-06-01T12:00:00Z");
    f.say("forge", &forge_chat, "user", "Forge lantern build", "2026-06-01T12:05:00Z");
    f.0.open_conn().unwrap().execute("UPDATE dots SET enabled = 0 WHERE id = 'forge'", []).unwrap();

    let answer = search(&f.0, "lantern").unwrap();
    assert!(!answer.more);
    assert_eq!(answer.found.len(), 2);
    assert_eq!(answer.found[0].kind, Kind::Chat);
    assert_eq!(answer.found[0].agent, "scout");
    assert_eq!(answer.found[0].id, scout_chat);
    assert_eq!(answer.found[0].title, "Field notes");
    assert_eq!(answer.found[0].by, Some(By::Eva));
    assert_eq!(answer.found[0].message_id, Some(scout_msg));
    assert_eq!(answer.found[0].line, "Found lantern in the shed.");

    assert_eq!(answer.found[1].kind, Kind::Chat);
    assert_eq!(answer.found[1].agent, "eva");
    assert_eq!(answer.found[1].id, "");
    assert_eq!(answer.found[1].title, "Earlier messages");
    assert_eq!(answer.found[1].by, Some(By::You));
    assert_eq!(answer.found[1].message_id, Some(earlier_msg));

    // Only agents with pre-thread messages appear when searching "earlier".
    let earlier_hits = search(&f.0, "earlier").unwrap();
    assert_eq!(earlier_hits.found.len(), 1);
    assert_eq!((earlier_hits.found[0].agent.as_str(), earlier_hits.found[0].id.as_str(), earlier_hits.found[0].at.as_str()), ("eva", "", "2026-06-01T09:00:00Z"));
}

#[test]
fn finds_archived_chats_and_sessions_but_never_deleted_chats() {
    let f = Fixture::new();
    let kept = f.thread("eva", "Old archive", None, "2026-06-01T10:00:00Z");
    f.say("eva", &kept, "user", "Check compass bearings.", "2026-06-01T10:01:00Z");
    assert!(f.0.archive_thread("eva", &kept, true).unwrap());

    let gone = f.thread("eva", "Deleted compass", None, "2026-06-01T12:00:00Z");
    f.say("eva", &gone, "user", "Deleted compass message.", "2026-06-01T12:01:00Z");
    assert!(f.0.delete_thread("eva", &gone).unwrap());

    f.session("ws_arch", "Archived work", None, "", "eva", true, "2026-06-01T11:00:00Z");
    f.event("ws_arch", 1, "user_message", json!({ "message": "Calibrate compass" }), "2026-06-01T11:01:00Z");

    let answer = search(&f.0, "compass").unwrap();
    assert!(!answer.more);
    assert_eq!(answer.found.len(), 2);
    assert_eq!((answer.found[0].kind, answer.found[0].id.as_str(), answer.found[0].archived), (Kind::Session, "ws_arch", true));
    assert_eq!(answer.found[0].message_id, None);
    assert_eq!((answer.found[1].kind, answer.found[1].id.as_str(), answer.found[1].archived), (Kind::Chat, kept.as_str(), true));
}

#[test]
fn excludes_hidden_projects_for_both_chats_and_work_sessions() {
    let f = Fixture::new();
    f.project("p_shown", "demo-repo", true);
    f.project("p_hidden", "hidden-repo", false);

    let shown_chat = f.thread("eva", "Visible chat", Some("p_shown"), "2026-06-01T10:00:00Z");
    f.say("eva", &shown_chat, "user", "Deploy turbine update", "2026-06-01T10:01:00Z");

    let hidden_chat = f.thread("eva", "Hidden turbine chat", Some("p_hidden"), "2026-06-01T12:00:00Z");
    f.say("eva", &hidden_chat, "user", "Hidden turbine message", "2026-06-01T12:01:00Z");

    f.session("ws_shown", "Visible work", Some("p_shown"), "demo-repo", "eva", false, "2026-06-01T11:00:00Z");
    f.event("ws_shown", 1, "assistant_text", json!({ "text": "Turbine ready" }), "2026-06-01T11:01:00Z");

    f.session("ws_hidden", "Hidden turbine work", Some("p_hidden"), "hidden-repo", "eva", false, "2026-06-01T13:00:00Z");
    f.event("ws_hidden", 1, "user_message", json!({ "message": "Hidden turbine session" }), "2026-06-01T13:01:00Z");

    let answer = search(&f.0, "turbine").unwrap();
    assert_eq!(answer.found.len(), 2);
    assert_eq!((answer.found[0].id.as_str(), answer.found[0].project.as_str()), ("ws_shown", "demo-repo"));
    assert_eq!((answer.found[1].id.as_str(), answer.found[1].project.as_str()), (shown_chat.as_str(), "demo-repo"));
}

#[test]
fn work_is_found_by_what_was_said_and_never_by_tools_or_thoughts() {
    let f = Fixture::new();
    f.session("ws_said", "Garden", None, "", "eva", false, "2026-06-01T10:00:00Z");
    f.event("ws_said", 1, "user_message", json!({ "text": "Inspect the old log" }), "2026-06-01T10:01:00Z");
    f.event("ws_said", 2, "tool_start", json!({ "tool_name": "bash", "command": "echo toolonlyword" }), "2026-06-01T10:03:00Z");
    f.event("ws_said", 3, "tool_end", json!({ "output": "tooloutputword" }), "2026-06-01T10:03:05Z");
    f.event("ws_said", 4, "thinking_text", json!({ "text": "thoughtonlyword" }), "2026-06-01T10:03:06Z");
    f.event("ws_said", 5, "assistant_text", json!({ "text": "The petals are clean.\nNothing else." }), "2026-06-01T10:04:00Z");
    f.session("ws_title", "Petals guide", None, "", "codex", false, "2026-06-01T07:00:00Z");
    f.event("ws_title", 1, "user_message", json!({ "message": "Just hello" }), "2026-06-01T07:01:00Z");
    f.session("ws_named", "Petals researcher", None, "", "eva", false, "2026-06-01T08:00:00Z");
    f.0.open_conn()
        .unwrap()
        .execute("UPDATE work_sessions SET assigned_agent='scout', assigned_name='Researcher' WHERE id='ws_named'", [])
        .unwrap();

    // A title that fits stands first, also when it is older. It needs no message.
    // Agent names match the sidebar list (`overview::agent_of`).
    let petals = search(&f.0, "petals").unwrap().found;
    assert_eq!(petals.iter().map(|h| (h.id.as_str(), h.agent.as_str(), h.by, h.line.as_str())).collect::<Vec<_>>(), [
        ("ws_named", "Researcher", None, ""),
        ("ws_title", "Codex CLI", None, ""),
        ("ws_said", "Eva Native", Some(By::Eva), "The petals are clean."),
    ]);
    // One word may stand in the title, the others in the message.
    assert_eq!(search(&f.0, "garden inspect").unwrap().found[0].by, Some(By::You));
    for ignored in ["toolonlyword", "tooloutputword", "thoughtonlyword", "bash"] {
        assert!(search(&f.0, ignored).unwrap().found.is_empty(), "{ignored}");
    }
}

#[test]
fn words_in_two_different_messages_do_not_match() {
    let f = Fixture::new();
    let chat = f.thread("eva", "Separate", None, "2026-06-01T10:00:00Z");
    f.say("eva", &chat, "user", "First message has cedar", "2026-06-01T10:01:00Z");
    f.say("eva", &chat, "assistant", "Second message has maple", "2026-06-01T10:02:00Z");

    f.session("ws_sep", "Separate work", None, "", "eva", false, "2026-06-01T10:00:00Z");
    f.event("ws_sep", 1, "user_message", json!({ "message": "Has cedar" }), "2026-06-01T10:01:00Z");
    f.event("ws_sep", 2, "assistant_text", json!({ "text": "Has maple" }), "2026-06-01T10:02:00Z");

    assert!(search(&f.0, "cedar maple").unwrap().found.is_empty());

    let both = f.thread("eva", "Together", None, "2026-06-01T11:00:00Z");
    f.say("eva", &both, "user", "Line one cedar\nLine two maple", "2026-06-01T11:01:00Z");
    let answer = search(&f.0, "cedar maple").unwrap();
    assert_eq!(answer.found.len(), 1);
    assert_eq!(answer.found[0].id, both);
}

#[test]
fn unicode_case_folding_finds_angstrom_and_cedilla() {
    let f = Fixture::new();
    let chat = f.thread("eva", "Physics", None, "2026-06-01T10:00:00Z");
    f.say("eva", &chat, "assistant", "Wavelength is 500 ÅNGSTRÖM today.", "2026-06-01T10:01:00Z");

    f.session("ws_uni", "Notes", None, "", "eva", false, "2026-06-01T11:00:00Z");
    f.event("ws_uni", 1, "assistant_text", json!({ "text": "Measured ŞEKER and ÅNGSTRÖM" }), "2026-06-01T11:01:00Z");

    let ang = search(&f.0, "ångström").unwrap();
    assert_eq!(ang.found.len(), 2);
    assert_eq!(ang.found[0].id, "ws_uni");
    assert_eq!(ang.found[1].id, chat);

    let cedilla = search(&f.0, "şeker").unwrap();
    assert_eq!(cedilla.found.len(), 1);
    assert_eq!(cedilla.found[0].id, "ws_uni");

    // Mixed ASCII + Unicode query also works.
    let mixed = search(&f.0, "wavelength ångström").unwrap();
    assert_eq!(mixed.found.len(), 1);
    assert_eq!(mixed.found[0].id, chat);
}

#[test]
fn stored_secret_does_not_come_back() {
    let f = Fixture::new();
    let vaulted = "vaulted-demo-secret-424242";
    f.0.secrets_vault.keep(&f.0, vaulted, "API_KEY").unwrap();
    let key_like = ["sk", "proj", &"sample".repeat(4)].join("-");

    let chat = f.thread("eva", "Normal title", None, "2026-06-01T10:00:00Z");
    // Write raw values directly into SQLite to simulate pre-existing unredacted rows.
    let conn = f.0.open_conn().unwrap();
    conn.execute(
        "UPDATE threads SET title = ?2 WHERE id = ?1",
        params![&chat, format!("Deploy {vaulted}")],
    )
    .unwrap();
    f.say(
        "eva",
        &chat,
        "assistant",
        &format!("Deploy used {vaulted} and {key_like} ok."),
        "2026-06-01T10:01:00Z",
    );

    let by_word = search(&f.0, "deploy").unwrap();
    assert_eq!(by_word.found.len(), 1);
    assert!(!by_word.found[0].line.contains(vaulted), "vaulted secret leaked in line: {}", by_word.found[0].line);
    assert!(!by_word.found[0].line.contains(&key_like), "key-like secret leaked in line: {}", by_word.found[0].line);
    assert!(!by_word.found[0].title.contains(vaulted), "vaulted secret leaked in title: {}", by_word.found[0].title);

    // Searching for the secret itself returns nothing.
    assert!(search(&f.0, vaulted).unwrap().found.is_empty());
    assert!(search(&f.0, &key_like).unwrap().found.is_empty());
}

#[test]
fn order_is_newest_first_one_result_each_and_caps_at_limit() {
    let f = Fixture::new();
    let chat = f.thread("eva", "Quartz chat", None, "2026-06-01T10:00:00Z");
    f.say("eva", &chat, "user", "Older quartz message", "2026-06-01T10:01:00Z");
    let newest_msg = f.say("eva", &chat, "assistant", "Newer quartz message", "2026-06-01T10:05:00Z");

    f.session("ws_one", "Quartz session", None, "", "eva", false, "2026-06-01T10:06:00Z");
    f.event("ws_one", 1, "user_message", json!({ "message": "Old quartz work" }), "2026-06-01T10:02:00Z");
    f.event("ws_one", 2, "assistant_text", json!({ "text": "Newest quartz work" }), "2026-06-01T10:06:00Z");

    let title_only = f.thread("scout", "Quartz title only", None, "2026-06-01T10:03:00Z");
    f.say("scout", &title_only, "user", "Unrelated body", "2026-06-01T10:03:00Z");

    let answer = search(&f.0, "quartz").unwrap();
    assert!(!answer.more);
    assert_eq!(answer.found.len(), 3);
    // Newest first across both kinds: ws_one (10:06), chat (10:05), title_only (10:03).
    assert_eq!(
        answer.found.iter().map(|h| (h.kind, h.id.as_str(), h.line.as_str(), h.message_id)).collect::<Vec<_>>(),
        vec![
            (Kind::Session, "ws_one", "Newest quartz work", None),
            (Kind::Chat, chat.as_str(), "Newer quartz message", Some(newest_msg)),
            (Kind::Chat, title_only.as_str(), "", None),
        ]
    );

    // Fewer than 2 characters returns empty without reading.
    for short in ["", " ", "q", "  Å  "] {
        let empty = search(&f.0, short).unwrap();
        assert!(empty.found.is_empty() && !empty.more, "short={short:?}");
    }

    // Over 40 distinct hits is cut to the newest 40.
    for i in 0..45 {
        let t = f.thread("eva", &format!("Many {i}"), None, &format!("2026-07-01T00:{:02}:00Z", i));
        f.say("eva", &t, "user", &format!("basalt item {i}"), &format!("2026-07-01T00:{:02}:00Z", i));
    }
    let capped = search(&f.0, "basalt").unwrap();
    assert_eq!(capped.found.len(), SHOWN);
    assert!(capped.more);
    assert_eq!(capped.found[0].at, "2026-07-01T00:44:00Z");
    assert_eq!(capped.found[SHOWN - 1].at, "2026-07-01T00:05:00Z");

    // The time is over: what is there comes at once, and it says that there may be more.
    let expired = super::search(&f.0, "basalt", Instant::now(), &AtomicBool::new(false)).unwrap();
    assert!(expired.more);

    // Chats and Work split the remaining time so a slow chat scan cannot starve Work.
    let t0 = Instant::now();
    let (chats_part, work_part) = split_until(t0, t0 + Duration::from_secs(3));
    assert_eq!((chats_part - t0, work_part - t0), (Duration::from_millis(1500), Duration::from_secs(3)));
    f.session("ws_budget", "Work budget", None, "", "eva", false, "2026-07-02T00:00:00Z");
    f.event("ws_budget", 1, "assistant_text", json!({ "text": "Found zircon in Work." }), "2026-07-02T00:01:00Z");
    let work_only = search_within(
        &f.0,
        "zircon",
        Some(Instant::now()),
        Instant::now() + Duration::from_secs(60),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(work_only.more && work_only.found.iter().any(|h| h.id == "ws_budget" && h.by == Some(By::Eva)));

    // Keyset rowid pagination jumps straight across huge deleted-rowid gaps.
    f.session("ws_gap", "Gap session", None, "", "eva", false, "2026-07-03T00:00:00Z");
    f.0.open_conn()
        .unwrap()
        .execute(
            "INSERT INTO work_session_events (rowid, session_id, seq, kind, payload_json, created_at)
             VALUES (500000000, 'ws_gap', 2, 'tool_end', '{\"output\":\"noise\"}', '2026-07-03T00:02:00Z')",
            [],
        )
        .unwrap();
    f.event("ws_gap", 1, "assistant_text", json!({ "text": "Spotted topaz across the gap." }), "2026-07-03T00:01:00Z");
    let gap_start = Instant::now();
    let gap_hit = super::search(&f.0, "topaz", Instant::now() + Duration::from_secs(2), &AtomicBool::new(false)).unwrap();
    assert_eq!(gap_hit.found.len(), 1);
    assert_eq!(gap_hit.found[0].id, "ws_gap");
    assert!(gap_start.elapsed() < Duration::from_secs(1), "rowid gap took {:?}", gap_start.elapsed());

    // An aborted request stops immediately without scanning messages.
    let stopped = super::search(&f.0, "basalt", Instant::now() + Duration::from_secs(60), &AtomicBool::new(true)).unwrap();
    assert!(stopped.found.is_empty() && stopped.more);
}

#[tokio::test]
async fn http_route_sets_no_store_checks_access_and_omits_message_id_on_sessions() {
    let f = Fixture::new();
    let chat = f.thread("eva", "Route chat", None, "2026-06-01T10:00:00Z");
    let msg_id = f.say("eva", &chat, "user", "Check harbor weather", "2026-06-01T10:01:00Z");
    f.session("ws_route", "Route work", None, "", "eva", false, "2026-06-01T10:02:00Z");
    f.event("ws_route", 1, "assistant_text", json!({ "text": "Harbor clear" }), "2026-06-01T10:02:00Z");

    let mut cfg = EvaConfig::default();
    cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
    let app = routes::<()>(Arc::new(cfg), f.0.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // Missing CF Access header is rejected.
    let denied_url = format!("{base}/api/search");
    let denied = tokio::task::spawn_blocking(move || {
        ureq::post(&denied_url).send_json(json!({ "q": "harbor" }))
    })
    .await
    .unwrap();
    assert!(matches!(denied, Err(ureq::Error::Status(403, _))));

    // Allowed email gets Cache-Control: no-store and exact JSON shape.
    let ok_url = format!("{base}/api/search");
    let (status, cache_control, body): (u16, String, Value) = tokio::task::spawn_blocking(move || {
        let resp = ureq::post(&ok_url)
            .set("cf-access-authenticated-user-email", "owner@example.com")
            .send_json(json!({ "q": "harbor" }))
            .unwrap();
        let status = resp.status();
        let cc = resp.header("cache-control").unwrap_or("").to_string();
        let json: Value = resp.into_json().unwrap();
        (status, cc, json)
    })
    .await
    .unwrap();
    assert_eq!(status, 200);
    assert_eq!(cache_control, "no-store");
    assert_eq!(body["more"], json!(false));
    let found = body["found"].as_array().unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(found[0]["kind"], "session");
    assert!(found[0].get("message_id").is_none(), "session must not have message_id: {}", found[0]);
    assert_eq!(found[1]["kind"], "chat");
    assert_eq!(found[1]["message_id"], json!(msg_id));
}

#[test]
#[ignore]
fn perf_100k_messages_and_200k_work_events() {
    let f = Fixture::new();
    let mut conn = f.0.open_conn().unwrap();
    let filler = "lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore magna aliqua ut enim ad minim veniam quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla pariatur excepteur sint occaecat cupidatat non proident sunt in culpa qui officia";
    assert!(filler.len() >= 400);
    let body_400 = &filler[..400];

    let fill_start = Instant::now();
    {
        let tx = conn.transaction().unwrap();
        // 500 threads x 200 messages = 100,000 messages of ~400 chars.
        {
            let mut ins_t = tx
                .prepare("INSERT INTO threads (id, dot_id, title, created_at, updated_at) VALUES (?1, 'eva', ?2, ?3, ?3)")
                .unwrap();
            let mut ins_m = tx
                .prepare("INSERT INTO messages (dot_id, thread_id, sender, model_used, content, created_at) VALUES ('eva', ?1, ?2, '', ?3, ?4)")
                .unwrap();
            for t in 0..500usize {
                let tid = format!("t_{t:04}");
                let ts = format!("2026-01-{:02}T{:02}:00:00Z", (t % 28) + 1, t % 24);
                ins_t.execute(params![&tid, format!("Thread {t}"), &ts]).unwrap();
                for m in 0..200usize {
                    let idx = t * 200 + m;
                    let sender = if m % 2 == 0 { "user" } else { "assistant" };
                    let content = if idx == 42_123 {
                        format!("{} rarequasarneedle {}", &body_400[..180], &body_400[200..])
                    } else if idx % 10 == 0 {
                        format!("{} frequentpebble {}", &body_400[..180], &body_400[200..])
                    } else {
                        body_400.to_string()
                    };
                    let mts = format!("2026-01-{:02}T{:02}:{:02}:{:02}Z", (t % 28) + 1, t % 24, m / 4, m % 60);
                    ins_m.execute(params![&tid, sender, &content, &mts]).unwrap();
                }
            }
        }
        // 500 work sessions x 400 events = 200,000 work events.
        {
            let mut ins_w = tx
                .prepare(
                    "INSERT INTO work_sessions (id, project_name, cwd, harness, status, title, archived, created_at, updated_at)
                     VALUES (?1, 'demo-repo', '/home/user/demo-repo', 'eva', 'ended', ?2, 0, ?3, ?3)",
                )
                .unwrap();
            let mut ins_e = tx
                .prepare(
                    "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .unwrap();
            let normal_user = json!({ "message": &body_400[..200] }).to_string();
            let normal_asst = json!({ "text": &body_400[..200] }).to_string();
            let normal_tool = json!({ "tool_name": "bash", "output": &body_400[..200] }).to_string();
            let freq_asst = json!({ "text": format!("frequentpebble {}", &body_400[..180]) }).to_string();
            let rare_asst = json!({ "text": format!("rarequasarneedle {}", &body_400[..180]) }).to_string();
            for s in 0..500usize {
                let sid = format!("ws_{s:04}");
                let ts = format!("2026-02-{:02}T{:02}:00:00Z", (s % 28) + 1, s % 24);
                ins_w.execute(params![&sid, format!("Session {s}"), &ts]).unwrap();
                for e in 0..400usize {
                    let idx = s * 400 + e;
                    let (kind, payload): (&str, &str) = if idx == 88_888 {
                        ("assistant_text", &rare_asst)
                    } else if e % 4 == 0 {
                        ("user_message", &normal_user)
                    } else if e % 4 == 1 {
                        if idx % 20 == 1 {
                            ("assistant_text", &freq_asst)
                        } else {
                            ("assistant_text", &normal_asst)
                        }
                    } else if e % 4 == 2 {
                        ("tool_start", &normal_tool)
                    } else {
                        ("tool_end", &normal_tool)
                    };
                    let ets = format!("2026-02-{:02}T{:02}:{:02}:{:02}Z", (s % 28) + 1, s % 24, (e / 7) % 60, e % 60);
                    ins_e.execute(params![&sid, (e + 1) as i64, kind, payload, &ets]).unwrap();
                }
            }
        }
        tx.commit().unwrap();
    }
    eprintln!("filled 100k messages + 200k work events in {:?}", fill_start.elapsed());

    for (label, q) in [
        ("rare word", "rarequasarneedle"),
        ("frequent word", "frequentpebble"),
        ("missing word", "definitelynotpresentanywhere999"),
    ] {
        let t0 = Instant::now();
        let ans = search(&f.0, q).unwrap();
        let dt = t0.elapsed();
        eprintln!("{label} ({q}): {:?}, found={}, more={}", dt, ans.found.len(), ans.more);
    }
}

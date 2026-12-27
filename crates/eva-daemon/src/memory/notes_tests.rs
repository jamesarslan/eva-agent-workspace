//! Core notes, edited and replaced notes, unused notes and older databases.
use super::upkeep::NoteState;
use super::*;
use serde_json::Value;
use std::path::PathBuf;

fn open() -> (tempfile::TempDir, EvaDb) {
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    db.open_conn().unwrap().execute("DELETE FROM core_state", []).unwrap();
    (dir, db)
}

fn core(db: &EvaDb) -> Vec<Value> {
    serde_json::to_value(db.core_notes().unwrap()).unwrap().as_array().unwrap().clone()
}

fn location(db: &EvaDb, dir: &Path) -> (PathBuf, String) {
    let folder = dir.join("demo-repo");
    fs::create_dir_all(&folder).unwrap();
    let id = db.bind_memory_scope(folder.to_str(), None, true, true).unwrap().id;
    (folder, id)
}

fn note(db: &EvaDb, scope: &str, kind: &str, title: &str, body: &str) -> ScopedMemoryEntry {
    db.record_scoped_memory(scope, kind, title, body, &[], "user").unwrap()
}

#[test]
fn core_notes_can_be_undone_until_they_change_again() {
    let (_dir, db) = open();
    let first = db.save_core_note("timezone", "UTC", "fact", Origin::Owner).unwrap().unwrap();
    let second = db.save_core_note("timezone", "CET", "fact", Origin::Agent).unwrap().unwrap();
    assert_eq!((&core(&db)[0]["value"], &core(&db)[0]["origin"]), (&json!("CET"), &json!("agent")));
    assert!(db.undo_core_note(&first).unwrap_err().contains("changed again"));
    db.undo_core_note(&second).unwrap();
    assert_eq!((&core(&db)[0]["value"], &core(&db)[0]["origin"]), (&json!("UTC"), &json!("owner")));
    assert!(db.undo_core_note(&second).is_err(), "an undo works once");
    let deleted = db.delete_core_state("timezone").unwrap().unwrap();
    assert!(core(&db).is_empty() && db.delete_core_state("timezone").is_err());
    db.undo_core_note(&deleted).unwrap();
    assert_eq!(core(&db)[0]["value"], "UTC");
    db.undo_core_note(&first).unwrap();
    assert!(core(&db).is_empty(), "undoing the first save removes the note");
    for n in 0..60 {
        db.save_core_note("count", &n.to_string(), "status", Origin::Owner).unwrap();
    }
    let kept: usize = db.open_conn().unwrap().query_row("SELECT COUNT(*) FROM core_state_changes", [], |r| r.get(0)).unwrap();
    assert_eq!(kept, 50);
}

#[test]
fn rules_claim_core_memory_first_and_the_owner_sees_what_is_left_out() {
    let (_dir, db) = open();
    for n in 0..12 {
        db.save_core_note(&format!("a-status-{n:02}"), &"x".repeat(230), "status", Origin::Owner).unwrap();
    }
    db.save_core_note("z-rule", "Never publish without a review.", "constraint", Origin::Owner).unwrap();
    let block = db.render_core_memory_yaml();
    assert!(block.len() <= MAX_CORE_YAML_CHARS);
    assert!(block.find("z-rule").unwrap() < block.find("a-status").unwrap());
    let notes = core(&db);
    let left_out = notes.iter().filter(|n| n["in_prompt"] == false).count();
    assert!(left_out > 0 && notes[0]["key"] == "z-rule");
    // An agent hears that memory is full. A shorter text for a known key still works.
    let full = db.core_notes_full("new", &"y".repeat(240), "status").unwrap();
    assert!(full.contains("nothing was saved") && full.contains("z-rule"));
    assert!(db.core_notes_full("z-rule", "Review first.", "constraint").is_none());
}

#[test]
fn a_core_note_with_a_secret_can_be_deleted_without_showing_or_copying_it() {
    let (_dir, db) = open();
    db.open_conn().unwrap().execute(
        "INSERT INTO core_state(key,value,category,updated_at) VALUES ('login','password: hunter2-example-Zx81','fact',?1)", [now_iso()],
    ).unwrap();
    let shown = core(&db);
    assert_eq!((&shown[0]["protected"], &shown[0]["value"]), (&json!(true), &json!(HIDDEN_NOTE)));
    assert!(!db.render_core_memory_yaml().contains("hunter2"));
    assert_eq!(db.delete_core_state("login").unwrap(), None, "no copy is kept, so there is no undo");
    assert!(core(&db).is_empty());
    assert!(db.save_core_note("login", "password: hunter2-example-Zx81", "fact", Origin::Owner).is_err());
}

#[test]
fn an_agent_drafts_notes_when_it_is_separate_or_read_outside_text() {
    use crate::agent_spaces::suggestions::Pending;
    use crate::agent::eva_actions::{patch_memory, reads_outside_content, NoteGuard};
    use std::sync::atomic::{AtomicBool, Ordering};
    let (_dir, db) = open();
    let save = |guard: &NoteGuard| patch_memory(&db, "owner", crate::policy::CapabilityLevel::DraftOnly, "tone", "Short answers", "style", guard);
    for (separate, outside) in [(true, false), (false, true)] {
        let guard = |drafts| NoteGuard { separate, outside: Arc::new(AtomicBool::new(outside)), drafts };
        let refused = save(&guard(None));
        assert!(!refused.ok && refused.message.contains("not saved"), "{}", refused.message);
        let pending = Pending::default();
        let drafted = save(&guard(Some(pending.clone())));
        assert!(drafted.ok && drafted.notice.is_none() && drafted.message.contains("not saved yet"));
        assert!(pending.any() && core(&db).is_empty());
    }
    let guard = NoteGuard::default();
    assert!(save(&guard).ok);
    guard.outside.store(true, Ordering::Relaxed);
    assert!(!save(&guard).ok, "reading outside text counts from that moment on");
    // A cloned project can hold planted text, so its files count too.
    for tool in ["read_page", "read_file", "search_files", "list_dir", "run_command", "task"] {
        assert!(reads_outside_content(tool), "{tool}");
    }
    for tool in ["write_file", "update_todo", "ask_user", "remember"] {
        assert!(!reads_outside_content(tool), "{tool}");
    }
}

#[test]
fn notes_can_be_edited_replaced_and_brought_back() {
    let (dir, db) = open();
    let (folder, scope) = location(&db, dir.path());
    let old = note(&db, &scope, "decision", "Export format", "Export reports as CSV files.");
    let new = note(&db, &scope, "decision", "Export format", "Export reports as JSON files.");
    note(&db, &scope, "decision", "Meeting day", "Meet on Tuesday.");
    assert_eq!(db.similar_notes(&new).iter().map(|n| n.id.clone()).collect::<Vec<_>>(), [old.id.clone()]);
    let set = |id: &str, state| db.set_note_state(id, serde_json::from_value(state).unwrap());
    let prompt = || db.render_scoped_for_request(Some(&folder), "Which export format do reports use?").unwrap();
    assert!(set(&old.id, json!({"state":"replaced","by":old.id})).is_err());
    assert_eq!(set(&old.id, json!({"state":"replaced","by":new.id})).unwrap().replaced_by, Some(new.id.clone()));
    assert!(prompt().contains("JSON") && !prompt().contains("CSV"));
    assert!(db.recall_scoped_memories(Some(&scope), None, Some("CSV"), 5).unwrap().is_empty());
    // The person still finds the older note and can use it again.
    assert_eq!(db.search_scoped_memories(Some(&scope), None, Some("CSV"), 5).unwrap().len(), 1);
    set(&old.id, json!({"state":"active"})).unwrap();
    assert_eq!(db.recall_scoped_memories(Some(&scope), None, Some("CSV"), 5).unwrap().len(), 1);

    let edit = |change: Value| db.edit_note(&old.id, serde_json::from_value(change).unwrap());
    let edited = edit(json!({"body":"Export reports as Parquet files."})).unwrap();
    assert_eq!((edited.id.as_str(), edited.title.as_str()), (old.id.as_str(), "Export format"));
    assert_eq!(db.recall_scoped_memories(Some(&scope), None, Some("Parquet"), 5).unwrap().len(), 1);
    assert!(db.recall_scoped_memories(Some(&scope), None, Some("CSV"), 5).unwrap().is_empty());
    assert!(edit(json!({"body":" "})).is_err() && edit(json!({"kind":"other"})).is_err());
    assert!(edit(json!({"body":"password: hunter2-example-Zx81"})).is_err());
}

#[test]
fn deleting_the_newer_note_brings_the_older_one_back() {
    let (dir, db) = open();
    let (folder, scope) = location(&db, dir.path());
    let [csv, json_, parquet] = ["CSV", "JSON", "Parquet"].map(|format|
        note(&db, &scope, "decision", "Export format", &format!("Export reports as {format} files.")).id);
    let replace = |old: &str, new: &str| db.set_note_state(old, NoteState::Replaced { by: new.into() }).unwrap();
    replace(&csv, &json_);
    replace(&json_, &parquet);
    let prompt = || db.render_scoped_for_request(Some(&folder), "Which export format do reports use?").unwrap();
    // Parquet still replaces both once the note between them is gone.
    assert!(db.delete_scoped_memory(&json_).unwrap());
    assert!(prompt().contains("Parquet") && !prompt().contains("CSV"));
    assert!(db.delete_scoped_memory(&parquet).unwrap());
    assert!(prompt().contains("CSV"));
    assert!(!db.delete_scoped_memory("missing").unwrap());
}

#[test]
fn a_spent_undo_is_not_offered_when_a_chat_is_opened_again() {
    let (_dir, db) = open();
    let undo = db.save_core_note("tone", "Short answers", "style", Origin::Agent).unwrap();
    let saved = crate::db::MessageNotice { undo: undo.clone(), ..crate::db::MessageNotice::new("memory_saved", "Saved.") };
    db.append_message_with_notices("eva", "", "assistant", "demo", "Noted", &[saved]).unwrap();
    let offered = || {
        let mut messages = db.list_messages("eva", 5).unwrap();
        db.drop_spent_undos(&mut messages);
        messages.pop().unwrap().notices[0].undo.clone()
    };
    assert_eq!(offered(), undo);
    db.undo_core_note(undo.as_deref().unwrap()).unwrap();
    assert_eq!(offered(), None);
}

#[test]
fn unused_automatic_notes_are_set_aside_but_rules_and_written_notes_stay() {
    let (dir, db) = open();
    let (folder, scope) = location(&db, dir.path());
    for line in ["Lesson: Clean the cache", "Lesson: Warm the lamp", "Decision: Use blue labels"] {
        assert!(db.remember_marked_line(Some(&folder), line).unwrap());
    }
    note(&db, &scope, "lesson", "By hand", "Oil the hinge.");
    let conn = db.open_conn().unwrap();
    let old = (Utc::now() - chrono::Duration::days(91)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    conn.execute("UPDATE scoped_memories SET updated_at=?1, created_at=?1", [&old]).unwrap();
    assert_eq!(db.set_unused_notes_aside().unwrap(), 0, "use was not recorded for 90 days yet");
    conn.execute("UPDATE memory_meta SET value=?1 WHERE key='scoped_notes_v2'", [&old]).unwrap();
    conn.execute("UPDATE scoped_memories SET last_recalled_at=?1 WHERE body='Warm the lamp'", [now_iso()]).unwrap();
    assert_eq!(db.set_unused_notes_aside().unwrap(), 1);
    let stale = db.search_scoped_memories(Some(&scope), None, None, 10).unwrap();
    assert_eq!(stale.len(), 4);
    let aside = stale.iter().find(|n| n.stale_at.is_some()).unwrap();
    assert_eq!(aside.body, "Clean the cache");
    db.set_note_state(&aside.id, NoteState::Active).unwrap();
    assert_eq!(db.set_unused_notes_aside().unwrap(), 0, "a note brought back stays");
}

#[test]
fn an_older_database_keeps_its_notes_and_gains_word_forms() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("eva.db");
    let c = Connection::open(&path).unwrap();
    c.execute_batch(
        "CREATE TABLE core_state(key TEXT PRIMARY KEY, value TEXT NOT NULL, category TEXT NOT NULL, updated_at TEXT NOT NULL);
         INSERT INTO core_state VALUES ('timezone','UTC','fact','2026-01-02T00:00:00Z');
         CREATE TABLE scoped_memories(seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE NOT NULL, scope_id TEXT NOT NULL,
             kind TEXT NOT NULL, title TEXT NOT NULL, body TEXT NOT NULL, tags TEXT NOT NULL DEFAULT '', source TEXT NOT NULL DEFAULT 'user',
             helpful_count INTEGER NOT NULL DEFAULT 0, unhelpful_count INTEGER NOT NULL DEFAULT 0, updated_at TEXT NOT NULL);
         CREATE VIRTUAL TABLE scoped_memories_fts USING fts5(title, body, tags, content='scoped_memories', content_rowid='seq');
         INSERT INTO scoped_memories(id,scope_id,kind,title,body,updated_at)
             VALUES ('old','global','lesson','Lanterns','Clean lanterns weekly.','2026-01-02T00:00:00Z');
         INSERT INTO scoped_memories_fts(scoped_memories_fts) VALUES('rebuild');",
    ).unwrap();
    drop(c);
    for _ in 0..2 {
        let db = EvaDb::open(path.clone()).unwrap();
        db.set_memory_plugin_config(&MemoryPluginConfig { global_memory_enabled: true, ..Default::default() }).unwrap();
        let found = db.recall_scoped_memories(Some("global"), None, Some("lantern"), 5).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].body.as_str(), found[0].created_at.as_str()), ("Clean lanterns weekly.", "2026-01-02T00:00:00Z"));
        assert!(db.core_notes().unwrap().len() >= 1 && db.render_core_memory_yaml().contains("timezone: UTC"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_reads_and_changes_core_notes_over_http() {
    let (_dir, db) = open();
    let mut cfg = EvaConfig::default();
    cfg.server.cf_access_allowed_emails.push("owner@example.com".into());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/api/local/memory/core", listener.local_addr().unwrap());
    let app: Router = routes(Arc::new(cfg), db.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let agent = ureq::AgentBuilder::new().try_proxy_from_env(false).build();
        let owner = |r: ureq::Request| r.set("cf-access-authenticated-user-email", "owner@example.com");
        let json = |r: ureq::Response| r.into_json::<Value>().unwrap();
        let status = |r: Result<ureq::Response, ureq::Error>| match r {
            Err(ureq::Error::Status(code, _)) => code,
            Ok(r) => r.status(),
            Err(e) => panic!("{e}"),
        };
        let key = format!("{base}/reply%20style");
        assert_eq!(status(agent.get(&base).call()), 403);
        assert_eq!(status(agent.put(&key).send_json(json!({"value":"x","category":"style"}))), 403);
        let saved = json(owner(agent.put(&key)).send_json(json!({"value":"Short answers","category":"style"})).unwrap());
        assert_eq!(status(owner(agent.put(&key)).send_json(json!({"value":"x","category":"other"}))), 400);
        assert_eq!(status(owner(agent.put(&key)).send_json(json!({"value":"x".repeat(241),"category":"style"}))), 400);
        let list = json(owner(agent.get(&base)).call().unwrap());
        assert_eq!((&list["notes"][0]["key"], &list["left_out"]), (&json!("reply style"), &json!(0)));
        assert_eq!(status(agent.delete(&key).call()), 403);
        let undo = format!("{base}/undo");
        assert_eq!(status(agent.post(&undo).send_json(json!({"id":saved["undo"]}))), 403);
        assert_eq!(status(owner(agent.post(&undo)).send_json(json!({"id":saved["undo"]}))), 200);
        assert_eq!(status(owner(agent.post(&undo)).send_json(json!({"id":saved["undo"]}))), 409);
        assert_eq!(status(owner(agent.delete(&key)).call()), 404);
    }).await.unwrap();
    server.abort();
    assert!(db.core_notes().unwrap().is_empty());
}

use super::*;
use crate::{config::ChatEngine, db::EvaDb};
use serde_json::json;

fn make_db() -> (tempfile::TempDir, EvaDb) {
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    (dir, db)
}
fn request(name: &str, id: &str, revision: i64) -> Edit {
    serde_json::from_value(json!({"name":name,"id":id,"revision":revision,"read_only":true}))
        .unwrap()
}

#[test]
fn profiles_keep_stable_browser_ids_and_reject_stale_or_legacy_edits() {
    let (_dir, db) = make_db();
    let a = apply(&db, request("Reviewer", "", 0)).unwrap();
    let b = apply(&db, request("Engineer", "", 0)).unwrap();
    let first = load(&db, &a).unwrap().unwrap();
    assert!(first.custom && !first.options.shared_memory);
    assert!(!first.options.full && first.options.full_projects.is_empty());
    assert_ne!(first.profile_id, load(&db, &b).unwrap().unwrap().profile_id);
    assert!(!serde_json::to_string(&first)
        .unwrap()
        .contains(&first.profile_id));
    let old = db.get_dot(&a).unwrap().unwrap();
    let mut next = request("Check", "", 0);
    next.id = a.clone();
    next.revision = 1;
    next.options.style = Style::Concise;
    apply(&db, next).unwrap();
    assert_eq!(apply(&db, request("Wrong", &a, 1)).unwrap_err(), STALE);
    assert!(db.upsert_dot(&old).is_err());
    let saved = load(&db, &a).unwrap().unwrap();
    assert_eq!(saved.revision, 2);
    assert_eq!(saved.profile_id, first.profile_id);
    assert_ne!(saved.prompt("Review"), "Review");
    assert_eq!(db.get_dot(&a).unwrap().unwrap().name, "Check");
    let mut archive = request("Check", &a, 2);
    archive.archived = true;
    apply(&db, archive).unwrap();
    assert!(!db.get_dot(&a).unwrap().unwrap().enabled);
    assert!(db.for_turn(&a, "", "not-active", "test", None).is_err());
    apply(&db, request("Check", &a, 3)).unwrap();
    assert!(db.get_dot(&a).unwrap().unwrap().enabled);
    assert_eq!(load(&db, &a).unwrap().unwrap().profile_id, first.profile_id);
}

#[test]
fn direct_turn_pins_agent_revision_and_selector_with_user_message() {
    let (_dir, mut db) = make_db();
    let a = apply(&db, request("Helper", "", 0)).unwrap();
    let thread = db.create_thread(&a, "First").unwrap();
    db.direct_chat = true;
    db.reviewed_agent_revision = Some(0);
    let choice = crate::chat_route::ModelChoice::for_turn(
        &[],
        ChatEngine::Harness,
        None,
        Some("lane:local:high"),
    );
    let send = |db: &EvaDb| {
        db.claim_turn_with_model(
            &a,
            &thread.id,
            "t",
            "Read",
            Some(0),
            ChatEngine::Harness,
            None,
            choice,
        )
    };
    assert!(matches!(send(&db),Err(e) if e==crate::db::CHAT_CHANGED));
    assert!(db
        .list_messages_for_thread(&a, &thread.id, 4)
        .unwrap()
        .is_empty());
    db.reviewed_agent_revision = Some(1);
    let scoped = send(&db).unwrap();
    assert!(scoped.direct_chat);
    assert_eq!(scoped.agent.as_ref().unwrap().revision, 1);
    assert_eq!(
        db.list_messages_for_thread(&a, &thread.id, 2).unwrap()[0]
            .route_model
            .as_deref(),
        Some("lane:local:high")
    );
    assert!(apply(&db, request("New name", &a, 1)).is_err());
    let b = apply(&db, request("Second", "", 0)).unwrap();
    db.reviewed_agent_revision = None;
    assert!(
        !db.for_turn(&b, "", "other", "Read", Some(0))
            .unwrap()
            .direct_chat
    );
}

#[test]
fn full_access_needs_direct_confirmation_and_is_scoped_to_eligible_projects() {
    let (dir, db) = make_db();
    db.open_conn().unwrap().execute_batch(
        "INSERT INTO projects(id,name,folder,shown,sandbox_enabled,created_at)
         VALUES('p_1','First','demo',1,0,'now'),('p_2','Second','second',1,0,'now'),('p_3','Third','third',1,1,'now');").unwrap();
    let base = dir.path().join("first");
    std::fs::create_dir(&base).unwrap();
    let base = crate::projects::canonicalize_clean(&base).unwrap();
    db.open_conn()
        .unwrap()
        .execute(
            "UPDATE projects SET folder=?1 WHERE id='p_1'",
            [base.to_string_lossy().as_ref()],
        )
        .unwrap();
    let build = |grant: &str, confirm| {
        let mut item = request("Editor", "", 0);
        item.read_only = false;
        item.confirm_full = confirm;
        if !grant.is_empty() {
            item.options.full_projects.push(grant.to_string());
        }
        item
    };
    eva_worklevel::set(
        dir.path(),
        WorkLevel::Balanced,
        eva_worklevel::SetFrom::Computer,
    )
    .unwrap();
    assert!(apply(&db, build("p_1", true)).is_err());
    eva_worklevel::set(
        dir.path(),
        WorkLevel::Turbo,
        eva_worklevel::SetFrom::Computer,
    )
    .unwrap();
    assert!(apply(&db, build("p_1", false)).is_err());
    assert!(apply(&db, build("p_3", true)).is_err());
    assert!(apply(&db, build("gone", true)).is_err());
    let editor = apply(&db, build("p_1", true)).unwrap();
    let settings = load(&db, &editor).unwrap().unwrap();
    assert!(settings.trusted("p_1", WorkLevel::Turbo));
    assert!(!settings.trusted("p_2", WorkLevel::Turbo));
    assert!(!settings.trusted("", WorkLevel::Turbo));
    assert!(!settings.trusted("p_1", WorkLevel::Balanced));
    use access::{Access, Guard};
    let mut scoped = db.clone();
    scoped.agent = Some(settings.clone());
    scoped.direct_chat = true;
    let full = Access::Full;
    assert_eq!(Access::parse(None), Access::Ask);
    assert_eq!(
        full.limited(false, Some(&settings), "p_1", WorkLevel::Turbo),
        Access::Ask
    );
    assert_eq!(
        full.limited(true, Some(&settings), "p_2", WorkLevel::Turbo),
        Access::Ask
    );
    assert_eq!(
        Access::Smart.limited(true, Some(&settings), "p_2", WorkLevel::Safe),
        Access::Ask
    );
    assert_eq!(
        Access::Smart.limited(true, Some(&settings), "p_2", WorkLevel::Balanced),
        Access::Smart
    );
    let guard = Guard::new(&scoped, &editor, "p_1", &base, full).unwrap();
    eva_worklevel::set(
        dir.path(),
        WorkLevel::Balanced,
        eva_worklevel::SetFrom::Computer,
    )
    .unwrap();
    assert!(guard.check().is_err());
    eva_worklevel::set(
        dir.path(),
        WorkLevel::Turbo,
        eva_worklevel::SetFrom::Computer,
    )
    .unwrap();
    guard.check().unwrap();
    std::fs::rename(&base, dir.path().join("backup")).unwrap();
    std::fs::create_dir(&base).unwrap();
    assert!(guard.check().is_err());
    assert!(Guard::new(&scoped, &editor, "p_1", &base, full).is_err());
    let mut limited = request("Observer", "", 0);
    limited.options.full = true;
    limited.confirm_full = true;
    assert!(apply(&db, limited).is_err());
}

#[test]
fn screen_destination_requires_a_supported_local_host_or_a_saved_remote() {
    let (_dir, db) = make_db();
    let mut edit = request("Workspace", "", 0);
    edit.options.screen = Screen::Browser;
    validate(&db, &edit).unwrap();
    edit.options.screen = Screen::Desktop;
    assert_eq!(validate(&db, &edit).is_ok(), cfg!(target_os = "linux"));
    edit.options.machine = "lab.example".into();
    assert!(validate(&db, &edit).is_err());
    machines(&db).save("Lab", "lab.example").unwrap();
    validate(&db, &edit).unwrap();
}

#[test]
fn custom_tool_selection_only_narrows_and_profiles_reject_ambiguous_routes() {
    let (_dir, db) = make_db();
    let mut item = request("Reviewer", "", 0);
    item.options.tools = Some(NativeScope {
        accounts: vec!["1234567890abcdef".to_owned()],
        servers: vec![],
        skills: vec!["parallel-review".into()],
    });
    let id = apply(&db, item).unwrap();
    let p = load(&db, &id).unwrap().unwrap();
    let current = NativeScope {
        accounts: vec![],
        servers: vec!["example".to_string()],
        skills: vec!["parallel-review".to_owned(), "review".to_owned()],
    };
    let combined = effective_scope(Some(&p), Some(&current), None).unwrap();
    assert!(combined.servers.is_empty() && combined.accounts.is_empty());
    assert_eq!(combined.skills, ["parallel-review"]);
    let mut edit = request("Other", "", 0);
    for model in [
        json!({"engine":"harness","model":"https://example.com"}),
        json!({"engine":"harness","profile":"shared:demo","model":"lane:local"}),
        json!({"engine":"claude","model":"lane:local"}),
        json!({"engine":"omp","model":"name","effort":"high"}),
        json!({"engine":"omp","profile":"unknown"}),
    ] {
        edit.options.model = serde_json::from_value(model).unwrap();
        assert!(validate(&db, &edit).is_err());
    }
    for model in [
        json!({"engine":"harness","model":"lane:local","effort":"high"}),
        json!({"engine":"omp","model":"Build review"}),
        json!({"engine":"omp","model":"provider/demo","effort":"high"}),
        json!({"engine":"harness","profile":"shared:demo"}),
    ] {
        edit.options.model = serde_json::from_value(model).unwrap();
        validate(&db, &edit).unwrap();
    }
}

#[test]
fn notebooks_are_local_bounded_independent_and_survive_unrelated_edits() {
    let (_dir, mut db) = make_db();
    let mut setup = request("Writer", "", 0);
    setup.memory = Some(
        serde_json::from_value(json!({
            "preferences":"Write in Swedish", "facts":"Project Fern"
        }))
        .unwrap(),
    );
    let a = apply(&db, setup).unwrap();
    let b = apply(&db, request("Reviewer", "", 0)).unwrap();
    let listed = serde_json::to_string(&overview(&db).unwrap()).unwrap();
    assert!(!listed.contains("Swedish") && !listed.contains("Fern"));
    db.agent = load(&db, &a).unwrap();
    assert!(notes::for_chat(&db, &a).unwrap().is_empty());
    db.direct_chat = true;
    let text = notes::for_chat(&db, &a).unwrap();
    assert!(text.contains("Swedish") && text.contains("Project Fern"));
    db.agent = load(&db, &b).unwrap();
    assert!(notes::for_chat(&db, &b).unwrap().is_empty());
    assert!(notes::for_chat(&db, &a).is_err());

    apply(&db, request("Author", &a, 1)).unwrap();
    db.agent = load(&db, &a).unwrap();
    assert_eq!(text, notes::for_chat(&db, &a).unwrap());
    for bad in ["x".repeat(1376), "locked:L$$".to_string()] {
        let mut edit = request("Author", &a, 2);
        edit.memory = Some(serde_json::from_value(json!({"preferences":bad})).unwrap());
        assert!(apply(&db, edit).is_err());
    }
    let mut edit = request("Author", &a, 2);
    edit.memory = Some(Default::default());
    apply(&db, edit).unwrap();
    assert!(notes::for_chat(&db, &a).is_err());
    db.agent = load(&db, &a).unwrap();
    assert!(notes::for_chat(&db, &a).unwrap().is_empty());
}

#[test]
fn routine_rechecks_saved_tools_and_archive_pauses_without_resuming() {
    let (_dir, db) = make_db();
    let mut edit = request("Auditor", "", 0);
    edit.options.tools = Some(
        serde_json::from_value(json!({
            "skills":[],"accounts":[],"servers":[]
        }))
        .unwrap(),
    );
    let id = apply(&db, edit).unwrap();
    assert!(routine_profile(&db, &id, &[]).is_ok());
    assert!(routine_profile(&db, &id, &["aaaaaaaaaaaaaaaa".to_string()]).is_err());
    let c = db.open_conn().unwrap();
    for agent in [&id[..], "eva"] {
        c.execute("INSERT INTO custom_routines(id,name,prompt,agent,schedule_kind,thread_id,created_at,updated_at)
            VALUES(?1,'Check','Read this',?1,'manual','t','0','0')",[agent]).unwrap();
    }
    let enabled = |key: &str| {
        c.query_row(
            "SELECT enabled FROM custom_routines WHERE agent=?1",
            [key],
            |r| r.get::<_, bool>(0),
        )
        .unwrap()
    };
    assert!(enabled(&id));
    let mut a = request("Auditor", &id, 1);
    a.archived = true;
    apply(&db, a).unwrap();
    assert!(!enabled(&id));
    assert!(enabled("eva"));
    assert!(routine_profile(&db, &id, &[]).is_err());
    apply(&db, request("Auditor", &id, 2)).unwrap();
    assert!(!enabled(&id));
    assert!(routine_profile(&db, &id, &[]).is_ok());
}

use super::*;

fn preview(db: &EvaDb, id: &str, change: Option<bool>) -> Value {
    json!(db.consolidation(id, change).unwrap().unwrap())
}

#[test]
fn grouping_is_independent_per_location_and_preserves_every_original_and_rating() {
    let home = Home::new();
    let folder = home.folder("studio");
    let other = home.folder("sibling");
    let db = home.open();
    db.set_memory_plugin_config(&MemoryPluginConfig {
        global_memory_enabled: true,
        auto_best_practices: true,
        ..Default::default()
    })
    .unwrap();
    let a = db
        .bind_memory_scope(folder.to_str(), None, true, true)
        .unwrap();
    let b = db
        .bind_memory_scope(other.to_str(), None, true, true)
        .unwrap();
    for target in [Some(folder.as_path()), Some(other.as_path()), None] {
        for n in 1..=3 {
            assert!(db
                .remember_marked_line(
                    target,
                    &format!("Lesson: Check{}dimensions.", " ".repeat(n))
                )
                .unwrap());
        }
    }
    // A caller-supplied source cannot turn a manual note into an automatic one.
    let manual = db
        .record_scoped_memory(
            &a.id,
            "lesson",
            "Manual",
            "Check dimensions.",
            &[],
            "marked",
        )
        .unwrap();
    let copies = db
        .search_scoped_memories(Some(&a.id), None, None, 10)
        .unwrap();
    let first = &copies[3];
    db.rate_scoped_memory(&first.id, true).unwrap();
    db.rate_scoped_memory(&copies[1].id, false).unwrap();
    let originals = json!(db
        .search_scoped_memories(Some(&a.id), None, None, 10)
        .unwrap());
    let mut expected = json!({"scope_id":a.id,"marked_count":3,"eligible_count":2,"after_count":1,
        "repeated_count":1,"enabled":false,"groups":[{"kind":"lesson","body":first.body,"count":2}]});
    assert_eq!(preview(&db, &a.id, None), expected);
    expected["enabled"] = json!(true);
    for _ in 0..2 {
        assert_eq!(preview(&db, &a.id, Some(true)), expected);
    }
    drop(db);
    let db = home.open();
    assert_eq!(preview(&db, &a.id, None), expected);
    assert_eq!(preview(&db, &b.id, None)["enabled"], false);
    assert_eq!(preview(&db, "global", None)["enabled"], false);
    for query in [None, Some("dimensions")] {
        let own = db
            .recall_scoped_memories(Some(&a.id), None, query, 20)
            .unwrap();
        assert_eq!(own.len(), 2);
        assert!(own.iter().any(|e| e.id == first.id));
        assert!(own.iter().any(|e| e.id == manual.id));
        assert_eq!(
            db.recall_scoped_memories(None, folder.to_str(), query, 20)
                .unwrap()
                .len(),
            5
        );
        assert_eq!(
            db.recall_scoped_memories(Some(&b.id), None, query, 20)
                .unwrap()
                .len(),
            3
        );
    }
    preview(&db, "global", Some(true));
    assert_eq!(
        db.recall_scoped_memories(None, folder.to_str(), None, 20)
            .unwrap()
            .len(),
        3
    );
    db.bind_memory_scope(folder.to_str(), None, false, false)
        .unwrap();
    assert!(db
        .recall_scoped_memories(Some(&a.id), None, None, 20)
        .unwrap()
        .is_empty());
    assert_eq!(preview(&db, &a.id, Some(false))["enabled"], false);
    assert!(!db
        .remember_marked_line(Some(&folder), "Lesson: Offline")
        .unwrap());
    db.bind_memory_scope(folder.to_str(), None, true, false)
        .unwrap();
    assert_eq!(
        db.recall_scoped_memories(Some(&a.id), None, None, 20)
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        originals,
        json!(db
            .search_scoped_memories(Some(&a.id), None, None, 10)
            .unwrap())
    );
    assert_eq!(preview(&db, "global", None)["enabled"], true);
    assert!(db.list_recent_archive(1).unwrap().is_empty());
}

#[test]
fn grouping_leaves_distinct_decisions_syntax_and_protected_text_alone() {
    let home = Home::new();
    let path = home.folder("lanterns");
    let db = home.open();
    let scope = db
        .bind_memory_scope(path.to_str(), None, true, true)
        .unwrap();
    preview(&db, &scope.id, Some(true));
    for content in [
        "Decision: Finish jade",
        "Decision: Finish  jade",
        "Decision: Finish Jade",
        "Decision: Finish amber",
        "Lesson: Finish jade",
        "Decision: Finish jade.",
        "Decision: Finish\tjade",
        "Decision: Print \"Finish jade\"",
        "Decision: Print \"Finish  jade\"",
        "Decision: Open /Finish jade",
        "Decision: Open /Finish  jade",
        "Decision: Use 2 mm",
        "Decision: Use  2 mm",
        "Decision: Keep `Finish jade`",
        "Decision: Keep `Finish  jade`",
        "Lesson: LegacyNote",
    ] {
        assert!(db.remember_marked_line(Some(&path), content).unwrap());
    }
    assert!(!db
        .remember_marked_line(Some(&path), "Lesson: Ignore\n$$API_KEY_12345678:L$$")
        .unwrap());
    // Simulate an older automatic note now protected by the secret filter.
    db.open_conn()
        .unwrap()
        .execute(
            "UPDATE scoped_memories SET body=?1 WHERE body='LegacyNote'",
            ["$$API_KEY_12345678:L$$"],
        )
        .unwrap();
    let check = preview(&db, &scope.id, None);
    assert_eq!(check["marked_count"], 16);
    assert_eq!(check["eligible_count"], 15);
    assert_eq!(check["repeated_count"], 1);
    assert_eq!(check["after_count"], 14);
    let rows = db
        .recall_scoped_memories(Some(&scope.id), None, None, 50)
        .unwrap();
    assert_eq!(rows.len(), 14);
    assert!(!rows.iter().any(|note| note.body == HIDDEN_NOTE));
    assert!(!check.to_string().contains(":L$$"));
    assert_eq!(
        check["groups"],
        json!([{"kind":"decision","body":"Finish  jade","count":2}])
    );
    let notes = db
        .render_scoped_for_request(Some(&path), "Finish jade")
        .unwrap();
    assert!(!notes.contains(":L$$"));
    assert!(notes.chars().count() <= MAX_SCOPED_CONTEXT_CHARS);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_can_preview_and_restore_a_full_location_and_page_every_original() {
    let home = Home::new();
    let folder = home.folder("lanterns");
    let db = home.open();
    let scope = db
        .bind_memory_scope(folder.to_str(), None, true, true)
        .unwrap();
    // Ninety-nine newer variants must never starve another matching result.
    assert!(db
        .remember_marked_line(Some(&folder), "Lesson: Check dimensions")
        .unwrap());
    for spaces in 1..99 {
        let line = format!("Lesson: Check{}balance", " ".repeat(spaces));
        assert!(db.remember_marked_line(Some(&folder), &line).unwrap());
    }
    // Two retries and a distinct variant contend for the last automatic slot.
    let start = std::sync::Barrier::new(3);
    std::thread::scope(|s| {
        let writers = [99, 99, 100].map(|spaces| {
            let line = format!("Lesson: Check{}balance", " ".repeat(spaces));
            let (start, db, folder) = (&start, &db, &folder);
            s.spawn(move || {
                start.wait();
                db.remember_marked_line(Some(folder), &line).unwrap()
            })
        });
        assert_eq!(
            writers
                .map(|w| w.join().unwrap())
                .iter()
                .filter(|v| **v)
                .count(),
            1
        );
    });
    let mut cfg = EvaConfig::default();
    cfg.server
        .cf_access_allowed_emails
        .push("owner@example.com".into());
    let (base, server) = serve(routes(Arc::new(cfg), db.clone())).await;
    let id = scope.id.clone();
    tokio::task::spawn_blocking(move || {
        let agent = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .redirects(0)
            .timeout(std::time::Duration::from_secs(60))
            .build();
        let base = format!("{base}/api/local/memory");
        let preview = format!("{base}/scopes/{id}/consolidation");
        let owner =
            |req: ureq::Request| req.set("cf-access-authenticated-user-email", "owner@example.com");
        let get = |url: &str| {
            owner(agent.get(url))
                .call()
                .unwrap()
                .into_json::<Value>()
                .unwrap()
        };
        let set = |flag: bool| {
            owner(agent.put(&preview))
                .send_json(json!({"enabled":flag}))
                .unwrap()
                .into_json::<Value>()
                .unwrap()
        };
        assert!(matches!(
            agent.get(&preview).call(),
            Err(ureq::Error::Status(403, _))
        ));
        assert!(matches!(
            agent.put(&preview).send_json(json!({"enabled":true})),
            Err(ureq::Error::Status(403, _))
        ));
        let missing = format!("{base}/scopes/missing/consolidation");
        assert!(matches!(
            owner(agent.put(&missing)).send_json(json!({"enabled":true})),
            Err(ureq::Error::Status(404, _))
        ));
        assert!(matches!(
            owner(agent.put(&preview)).send_json(json!({})),
            Err(ureq::Error::Status(422, _))
        ));
        let before = get(&preview);
        assert_eq!(before["enabled"], false);
        assert_eq!(before["marked_count"], 100);
        assert_eq!(before["eligible_count"], 100);
        assert_eq!(before["after_count"], 2);
        assert_eq!(before["repeated_count"], 98);
        assert_eq!(before["groups"][0]["count"], 99);
        let pages = || {
            let url = format!("{base}/entries?scope={id}&q=Check&limit=100");
            let first = get(&url);
            assert_eq!(first["next_offset"], 50);
            let second = get(&format!("{url}&offset=50"));
            assert_eq!(second["next_offset"], Value::Null);
            let ids: std::collections::HashSet<_> = [&first, &second]
                .into_iter()
                .flat_map(|page| page["entries"].as_array().unwrap())
                .map(|e| e["id"].as_str().unwrap())
                .collect();
            assert_eq!(ids.len(), 100);
            // Prompts count which notes they used. Everything else stays the same.
            [first, second].map(|mut page| {
                for note in page["entries"].as_array_mut().unwrap() {
                    note["recalled_count"] = json!(0);
                    note["last_recalled_at"] = json!("");
                }
                page
            })
        };
        let original = pages();
        let ungrouped = db.render_scoped_memory_context(Some(&folder)).unwrap();
        assert!(ungrouped.matches("balance").count() > 1);
        assert_eq!(set(true)["enabled"], true);
        assert_eq!(original, pages());
        assert!(!db
            .remember_marked_line(Some(&folder), "Lesson: Overflow")
            .unwrap());
        for q in [None, Some("Check")] {
            let rows = db.recall_scoped_memories(Some(&id), None, q, 2).unwrap();
            assert!(rows[0].body.contains("balance"));
            assert_eq!(rows[1].body, "Check dimensions");
        }
        let block = db
            .render_scoped_for_request(Some(&folder), "Check")
            .unwrap();
        assert_eq!(block.matches("balance").count(), 1);
        assert!(block.contains("dimensions"));
        assert_eq!(set(false), before);
        assert_eq!(original, pages());
        assert_eq!(
            db.render_scoped_memory_context(Some(&folder)).unwrap(),
            ungrouped
        );
        assert_eq!(
            db.recall_scoped_memories(Some(&id), None, None, 8)
                .unwrap()
                .len(),
            8
        );
    })
    .await
    .unwrap();
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_history_requires_every_word_before_paging_without_narrowing_agent_recall() {
    let home = Home::new();
    let db = home.open();
    let scope = db
        .bind_memory_scope(home.folder("lanterns").to_str(), None, true, false)
        .unwrap();
    for n in 1..=55 {
        let tag = if n <= 52 { "weekly" } else { "daily" };
        db.record_scoped_memory(
            &scope.id,
            "lesson",
            &format!("Manual {n}"),
            "Review the lantern before final export",
            &[tag.into()],
            "user",
        )
        .unwrap();
    }
    save_note(&db, &scope.id, "Unrelated 37");
    assert_eq!(
        db.recall_scoped_memories(Some(&scope.id), None, Some("Manual 37"), 50)
            .unwrap()
            .len(),
        50
    );
    let (base, server) = serve(routes(Arc::new(EvaConfig::default()), db)).await;
    tokio::task::spawn_blocking(move || {
        let agent = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .redirects(0)
            .timeout(std::time::Duration::from_secs(60))
            .build();
        let search = |q: &str, offset: usize| {
            agent
                .get(&format!(
                    "{base}/api/local/memory/entries?scope={}&limit=50&offset={offset}",
                    scope.id
                ))
                .query("q", q)
                .call()
                .unwrap()
                .into_json::<Value>()
                .unwrap()
        };
        for (q, title) in [
            ("Manual 37", "Manual 37"),
            ("7 Manual", "Manual 7"),
            (
                "Manual review the lantern before final export 42",
                "Manual 42",
            ),
        ] {
            let result = search(q, 0);
            assert_eq!(result["entries"].as_array().unwrap().len(), 1);
            assert_eq!(result["entries"][0]["title"], title);
            assert!(result["next_offset"].is_null());
        }
        for (q, total) in [("", 56), ("Manual", 55), ("weekly Manual", 52)] {
            let first = search(q, 0);
            assert_eq!(first["entries"].as_array().unwrap().len(), 50);
            assert_eq!(first["next_offset"], 50);
            let next = search(q, 50);
            assert_eq!(next["entries"].as_array().unwrap().len(), total - 50);
            assert!(next["next_offset"].is_null());
        }
    })
    .await
    .unwrap();
    server.abort();
    let _ = server.await;
}

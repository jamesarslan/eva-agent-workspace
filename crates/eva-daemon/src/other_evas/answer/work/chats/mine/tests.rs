use super::*;
use crate::harness_chat::tests::sse_text;
use crate::other_evas::work_tests::kit::{there, There};
use eva_harness::{QuestionBatch, QuestionItem};

impl There {
    async fn mine(&self, seen: &str, wait: u64) -> Option<Mine> {
        Mine::news(Here::of(&self.st, false).unwrap(), seen.into(), false, Instant::now() + Duration::from_secs(wait)).await
    }

    fn chat_of(&self, agent: &str, title: &str, project: Option<&str>, words: &str) -> String {
        let chat = self.st.db.create_thread_in_project(agent, title, project).unwrap().id;
        self.st.db.append_message_in_thread(agent, &chat, "user", "", words).unwrap();
        chat
    }

    fn sql(&self, sql: &str) {
        self.st.db.open_conn().unwrap().execute(sql, []).unwrap();
    }

    fn question(&self, chat: &str, words: &str) {
        let item = QuestionItem {
            id: "q1".into(), header: None, prompt: words.into(), options: Vec::new(), multi_select: false, allow_other: true, placeholder: None,
        };
        // Its answer is of no interest here, but the question waits only as long as somebody listens.
        std::mem::forget(self.st.questions.register("eva", chat, QuestionBatch { id: String::new(), title: None, intro: None, questions: vec![item] }));
    }
}

fn titles(mine: &Mine) -> Vec<&str> {
    mine.rows.iter().map(|line| line.row.title.as_str()).collect()
}

fn rfc3339(ts: chrono::DateTime<chrono::Utc>) -> String {
    ts.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn days_ago(days: i64) -> String {
    rfc3339(chrono::Utc::now() - chrono::Duration::days(days))
}

#[tokio::test]
async fn a_question_arriving_between_rows_and_badges_waits_for_the_next_list() {
    let there = there(vec![]);
    let chat = there.chat_of("eva", "A choice", Some(&there.project), "Choose a color.");
    let here = Here::of(&there.st, false).unwrap();
    let conn = here.db.open_conn().unwrap();
    let previous = all(&here).unwrap();
    let snapshot = all_rows(&here, &conn, Some(LOOKED_AT)).unwrap();
    there.question(&chat, "Which color?");
    assert!(asks(&here, &snapshot.rows, snapshot.approvals, &snapshot.questions).unwrap().is_empty());
    let idle = peer_list(&here, snapshot).unwrap();
    assert_eq!((idle.rows[0].state, idle.needs_you), (State::Idle, 0));
    assert_eq!(idle.mark, previous.mark);
    let current = all(&here).unwrap();
    assert_eq!((current.rows[0].state, current.needs_you), (State::NeedsYou, 1));
    assert_ne!(current.mark, previous.mark);
    let mine = read(&here, false).unwrap();
    assert_eq!(mine.asks[0].text, "Which color?");
    assert_eq!(mine.rows[0].row.state, State::NeedsYou);

    // Two questions in one chat count twice. Clearing them mid-read must not
    // produce the opposite mismatch, a waiting row and a zero badge.
    there.question(&chat, "Which size?");
    let waiting = all_rows(&here, &conn, Some(LOOKED_AT)).unwrap();
    for batch in there.st.questions.list_pending(Some("eva"), Some(&chat)) {
        there.st.questions.cancel_pending(&batch.id);
    }
    let captured = peer_list(&here, waiting).unwrap();
    assert_eq!((captured.rows[0].state, captured.needs_you), (State::NeedsYou, 2));
    assert_eq!(all(&here).unwrap().mark, previous.mark);

    // Approval totals also belong to the same read as their thread addresses.
    let before = all_rows(&here, &conn, Some(LOOKED_AT)).unwrap();
    there.sql(&format!(r#"INSERT INTO approvals (id,dedupe_key,source_dot,kind,title,body,action_payload_json,status,created_at)
        VALUES ('ap1','k1','eva','harness_tool','Review','','{{"thread_id":"{chat}"}}','pending','2026-12-01T09:00:00Z')"#));
    assert_eq!(peer_list(&here, before).unwrap().mark, previous.mark);
    let approval = all(&here).unwrap();
    assert_eq!((approval.rows[0].state, approval.needs_you), (State::NeedsYou, 1));
}

#[tokio::test]
async fn chats_of_all_agents_and_work_are_one_list_by_the_last_message_of_the_person() {
    let there = there(vec![sse_text("Hello.")]);
    let old = there.chat_of("eva", "Trip by train", None, "Plan a trip.");
    let scout = there.chat_of("scout", "Compare papers", Some(&there.project), "Compare them.");
    let scout_at = days_ago(2);
    let ws_at = days_ago(3);
    let eva_at = days_ago(4);
    let gone_at = days_ago(5);
    let hid_at = days_ago(1);
    let arch_at = days_ago(1);
    there.sql(&format!(
        "INSERT INTO work_sessions (id,project_id,project_name,cwd,harness,status,title,created_at,updated_at)
         VALUES ('ws_1',NULL,'demo-repo','/home/user/demo-repo','eva','idle','Fix the discount','{ws_at}','{ws_at}')"
    ));
    there.sql(&format!("UPDATE messages SET created_at='{scout_at}' WHERE dot_id='scout'"));
    there.sql(&format!("UPDATE messages SET created_at='{eva_at}' WHERE dot_id='eva'"));
    let mine = there.mine("", 0).await.unwrap();
    assert_eq!(titles(&mine), ["Compare papers", "Fix the discount", "Trip by train"]);
    assert_eq!(mine.rows[0].project_id.as_deref(), Some(there.project.as_str()));
    // An answer moves nothing, a new message of the person does.
    there.st.db.append_message_in_thread("eva", &old, "assistant", "", "Here is the plan.").unwrap();
    assert_eq!(titles(&there.mine("", 0).await.unwrap())[2], "Trip by train");
    there.st.db.append_message_in_thread("eva", &old, "user", "", "By the sea.").unwrap();
    assert_eq!(titles(&there.mine("", 0).await.unwrap())[0], "Trip by train");

    // Archiving a Work session alone makes the archive visible even with no archived chats.
    assert!(!mine.archived);
    there.sql("UPDATE work_sessions SET archived=1 WHERE id='ws_1'");
    let arch_work = there.mine("", 0).await.unwrap();
    assert_eq!((titles(&arch_work), arch_work.archived), (vec!["Trip by train", "Compare papers"], true));
    there.sql("UPDATE work_sessions SET archived=0 WHERE id='ws_1'");
    assert!(!there.mine("", 0).await.unwrap().archived);

    // A Work session whose project was deleted stays visible, while a hidden project stays hidden.
    there.sql("INSERT INTO projects (id, name, folder, shown, created_at) VALUES ('p_hid', 'hidden-repo', '/home/user/hidden-repo', 0, '2026-01-01T00:00:00Z')");
    there.sql(&format!(
        "INSERT INTO work_sessions (id,project_id,project_name,cwd,harness,status,title,created_at,updated_at)
         VALUES ('ws_gone','p_deleted','old-repo','/home/user/old-repo','eva','idle','Kept after delete','{gone_at}','{gone_at}'),
                ('ws_hid','p_hid','hidden-repo','/home/user/hidden-repo','eva','idle','Hidden work','{hid_at}','{hid_at}')"
    ));
    let with_proj = there.mine("", 0).await.unwrap();
    assert!(titles(&with_proj).contains(&"Kept after delete") && !titles(&with_proj).contains(&"Hidden work"), "{:?}", titles(&with_proj));
    there.sql("DELETE FROM work_sessions WHERE id IN ('ws_gone','ws_hid')");

    // Something put away is only told of.
    there.sql(&format!("UPDATE threads SET archived_at='{arch_at}' WHERE id='{scout}'"));
    let mine = there.mine("", 0).await.unwrap();
    assert_eq!((titles(&mine), mine.archived), (vec!["Trip by train", "Fix the discount"], true));
}

#[tokio::test]
async fn every_place_that_waits_has_one_row_with_its_question() {
    let there = there(vec![sse_text("Hello.")]);
    let logs = there.chat_of("eva", "Make room", None, "Make room.");
    let color = there.chat_of("eva", "A new logo", None, "Draw it.");
    assert!(there.mine("", 0).await.unwrap().asks.is_empty());
    for n in 1..3 {
        there.sql(&format!("INSERT INTO approvals (id,dedupe_key,source_dot,kind,title,body,action_payload_json,status,created_at)
            VALUES ('ap{n}','k{n}','eva','harness_tool','run rm logs/{n}.log','','{{\"thread_id\":\"{logs}\"}}','pending','2026-12-0{n}T09:00:00Z')"));
    }
    there.sql("INSERT INTO approvals (id,dedupe_key,source_dot,kind,title,body,action_payload_json,status,created_at)
        VALUES ('ap9','k9','dispatch','email_draft','Reply to the bakery','Dear all','{}','pending','2026-12-04T09:00:00Z')");
    there.question(&color, "Which  color?");
    let mine = there.mine("", 0).await.unwrap();
    let asks: Vec<_> = mine.asks.iter().map(|ask| (ask.kind, ask.title.as_str(), ask.id.as_str())).collect();
    assert_eq!(asks.len(), 3, "two steps of one chat are one row: {asks:?}");
    assert!(asks.contains(&(Where::Chat, "Make room", logs.as_str())) && asks.contains(&(Where::Chat, "A new logo", color.as_str())), "{asks:?}");
    assert_eq!(asks[2], (Where::Card, "Reply to the bakery", "ap9"), "what is in no chat is last");
    assert!(mine.asks.iter().any(|ask| ask.text == "Which color?") && mine.asks.iter().any(|ask| ask.text.starts_with("run rm logs/")), "{mine:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_waits_hears_of_a_question_and_of_nothing_else() {
    let there = there(vec![sse_text("Hello.")]);
    let chat = there.chat_of("eva", "A new logo", None, "Draw it.");
    let mark = there.mine("", 0).await.unwrap().mark;
    assert!(there.mine(&mark, 0).await.is_none(), "the same list does not travel again");
    let waits = there.mine(&mark, 20);
    let asks = async { there.question(&chat, "Which color?") };
    let (heard, ()) = tokio::join!(waits, asks);
    assert_eq!(heard.unwrap().asks.len(), 1);

    // Wait between looks grows with the cost of the last look and threads are indexed by updated_at.
    assert_eq!(wait_after(Duration::from_millis(5)), NEWS);
    assert_eq!(wait_after(Duration::from_millis(80)), Duration::from_millis(800));
    let indexed: bool = there
        .st
        .db
        .open_conn()
        .unwrap()
        .query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='threads_by_updated')", [], |r| r.get(0))
        .unwrap();
    assert!(indexed, "threads_by_updated index must exist");
}

#[tokio::test]
async fn the_menu_knows_what_somebody_uses() {
    let there = there(vec![sse_text("Hello.")]);
    let used = |mine: &Mine| (mine.used.routines, mine.used.agents, mine.used.build);
    assert_eq!(used(&there.mine("", 0).await.unwrap()), (false, false, false), "a new Eva has five agents that nobody asked for");
    there.chat_of("scout", "Compare papers", None, "Compare them.");
    assert_eq!(used(&there.mine("", 0).await.unwrap()), (false, true, false));
}

#[tokio::test]
async fn the_first_messages_of_an_old_eva_and_the_oldest_chats_are_there() {
    let there = there(vec![sse_text("Hello.")]);
    there.sql("INSERT INTO messages (dot_id,sender,model_used,content,created_at) VALUES ('eva','user','','Hello','2027-01-01T00:00:00Z')");
    for n in 0..SHOWN {
        there.chat_of("eva", &format!("Chat {n}"), None, "Hello.");
    }
    let mine = there.mine("", 0).await.unwrap();
    assert_eq!((mine.rows.len(), mine.more), (SHOWN, 1));
    let all = Mine::news(Here::of(&there.st, false).unwrap(), String::new(), true, Instant::now()).await.unwrap();
    assert_eq!((all.rows.len(), all.more, titles(&all).last().copied()), (SHOWN + 1, 0, Some("Earlier messages")));

    // Working and waiting rows older than the newest SHOWN are never cut away.
    let running_chat = there.chat_of("eva", "Old running chat", None, "Start.");
    let waiting_chat = there.chat_of("eva", "Old waiting chat", None, "Ask.");
    there.sql(&format!("UPDATE threads SET updated_at='2020-01-01T00:00:00Z' WHERE id IN ('{running_chat}','{waiting_chat}')"));
    there.sql(&format!("UPDATE messages SET created_at='2020-01-01T00:00:00Z' WHERE thread_id IN ('{running_chat}','{waiting_chat}')"));
    there.sql("INSERT INTO work_sessions (id,project_id,project_name,cwd,harness,status,title,created_at,updated_at)
        VALUES ('ws_old_run',NULL,'demo-repo','/home/user/demo-repo','eva','running','Old running work','2020-01-01T00:00:00Z','2020-01-01T00:00:00Z')");
    let _turn = crate::activity::TurnRecorder::start(&there.st.db, "eva", &running_chat, Box::new(|_| {}));
    there.question(&waiting_chat, "Still waiting?");
    let kept = there.mine("", 0).await.unwrap();
    let kept_titles = titles(&kept);
    assert!(kept_titles.contains(&"Old running chat"), "running chat was cut: {kept_titles:?}");
    assert!(kept_titles.contains(&"Old waiting chat"), "waiting chat was cut: {kept_titles:?}");
    assert!(kept_titles.contains(&"Old running work"), "running work was cut: {kept_titles:?}");
}

#[tokio::test]
async fn many_rows_keep_their_order_and_every_has_no_500_cap() {
    let there = there(vec![]);
    let total_chats = LOOKED_AT + 25;
    let base = chrono::Utc::now() - chrono::Duration::days(6);
    {
        let mut conn = there.st.db.open_conn().unwrap();
        let tx = conn.transaction().unwrap();
        {
            let mut ins_t = tx
                .prepare("INSERT INTO threads (id, dot_id, title, created_at, updated_at, project_id) VALUES (?1, 'eva', ?2, ?3, ?4, ?5)")
                .unwrap();
            let mut ins_m = tx
                .prepare("INSERT INTO messages (dot_id, thread_id, sender, model_used, content, created_at) VALUES ('eva', ?1, ?2, '', 'hi', ?3)")
                .unwrap();
            for n in 0..total_chats {
                let tid = format!("chat_{n:04}");
                let user_ts = base + chrono::Duration::minutes(n as i64 * 10);
                let user_at = rfc3339(user_ts);
                // Give chat_0505 a much later assistant reply so updated_at order differs from said order.
                let (asst_at, upd_at) = if n == total_chats - 20 {
                    let later = rfc3339(base + chrono::Duration::days(5));
                    (later.clone(), later)
                } else {
                    let s = rfc3339(user_ts + chrono::Duration::seconds(10));
                    (s.clone(), s)
                };
                let proj = (n % 7 == 0).then_some(there.project.as_str());
                ins_t.execute(rusqlite::params![&tid, format!("Chat {n:04}"), &user_at, &upd_at, proj]).unwrap();
                ins_m.execute(rusqlite::params![&tid, "user", &user_at]).unwrap();
                ins_m.execute(rusqlite::params![&tid, "assistant", &asst_at]).unwrap();
            }
            // Pre-thread message (always last, whatever its clock says).
            let future_at = rfc3339(base + chrono::Duration::days(40));
            tx.execute(
                "INSERT INTO messages (dot_id, thread_id, sender, model_used, content, created_at) VALUES ('eva', '', 'user', '', 'old', ?1)",
                [&future_at],
            )
            .unwrap();
            // Work session interleaved between chat_0504 and chat_0505 by its last user_message event,
            // with a much newer updated_at inside the active window.
            let ws_said = rfc3339(base + chrono::Duration::minutes((total_chats - 21) as i64 * 10 + 5));
            let ws_upd = rfc3339(base + chrono::Duration::days(4));
            tx.execute(
                "INSERT INTO work_sessions (id,project_id,project_name,cwd,harness,status,title,created_at,updated_at)
                 VALUES ('ws_mid',?1,'demo-repo','/home/user/demo-repo','eva','idle','Mid work',?2,?3)",
                rusqlite::params![&there.project, &ws_said, &ws_upd],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at)
                 VALUES ('ws_mid', 1, 'user_message', '{\"message\":\"go\"}', ?1)",
                [&ws_said],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let here = Here::of(&there.st, false).unwrap();
    let short = read(&here, false).unwrap();
    let every = read(&here, true).unwrap();
    assert_eq!(short.rows.len(), SHOWN);
    assert!(short.more > 0);
    // `every` has no 500 cap: all 525 chats + 1 Work session + 1 Earlier messages come back.
    assert_eq!((every.rows.len(), every.more), (total_chats + 2, 0));
    // Order is strictly descending by `said` and the top SHOWN match exactly.
    for pair in every.rows.windows(2) {
        assert!(pair[0].row.said >= pair[1].row.said, "out of order: {} < {}", pair[0].row.said, pair[1].row.said);
    }
    assert_eq!(
        short.rows.iter().map(|l| (&l.row.id, &l.row.said, &l.project_id)).collect::<Vec<_>>(),
        every.rows[..SHOWN].iter().map(|l| (&l.row.id, &l.row.said, &l.project_id)).collect::<Vec<_>>(),
    );
    assert_eq!(every.rows.last().unwrap().row.title, "Earlier messages");
    // The chat with a later assistant reply stays at its user-message position (not promoted to #0).
    let bumped_pos = every.rows.iter().position(|l| l.row.id == format!("chat_{:04}", total_chats - 20)).unwrap();
    assert_eq!(bumped_pos, 19, "assistant reply must not move chat ahead of newer user messages");
    // Project ids are carried along on both chats and Work sessions.
    assert_eq!(every.rows.iter().find(|l| l.row.id == "ws_mid").unwrap().project_id.as_deref(), Some(there.project.as_str()));
    assert_eq!(every.rows.iter().find(|l| l.row.id == "chat_0000").unwrap().project_id.as_deref(), Some(there.project.as_str()));

    // A waiting chat older than the 500th row is still never cut away when `every == false`.
    there.question("chat_0000", "Wait for oldest?");
    let with_oldest_wait = read(&here, false).unwrap();
    assert!(with_oldest_wait.rows.iter().any(|l| l.row.id == "chat_0000" && l.row.state == State::NeedsYou));

    // The summary for other computers keeps its cap.
    let remote = super::super::all(&here).unwrap();
    assert_eq!(remote.rows.len(), MAX_ROWS);
    assert!(remote.more > 0);
}

#[tokio::test]
async fn put_away_sessions_surface_archive_on_mine_and_remote_and_respect_protections() {
    let there = there(vec![]);
    let data = there.st.db.data_dir();
    let folder = crate::projects::get_project(&there.st.db, &there.project).unwrap().unwrap().folder;
    let work_native = data.join("work-native");
    let make_local = |id: &str, title: &str, age_days: i64, is_run: bool, pinned: bool| {
        let mut s = eva_harness::Session::create_in(&work_native, id, &folder).unwrap();
        s.use_model("local/demo", Default::default()).unwrap();
        s.append_message(eva_harness::Message::user(title)).unwrap();
        let file = work_native.join(format!("{id}.jsonl"));
        if is_run {
            eva_agent::chats::mark_run(&file).unwrap();
        }
        if pinned {
            eva_agent::chats::set_pinned(&file, true).unwrap();
        }
        let ts = days_ago(age_days);
        let len = std::fs::metadata(&file).unwrap().len() as i64;
        there.st.db.open_conn().unwrap().execute(
            "INSERT INTO work_sessions (id,project_id,project_name,cwd,harness,status,title,created_at,updated_at,kept_by,read_to)
             VALUES (?1,?2,'demo-repo',?3,'eva','idle',?4,?5,?5,'terminal',?6)",
            rusqlite::params![id, &there.project, &folder, title, &ts, len],
        ).unwrap();
        file
    };

    let _old_local = make_local("ws_old_chat", "Old local chat", 16, false, false);
    let _old_run = make_local("ws_old_run4", "Old seen run", 4, true, false);
    let unseen_file = make_local("ws_unseen4", "Unseen finished run", 4, true, false);
    let _pinned = make_local("ws_pinned20", "Pinned old chat", 20, false, true);
    let _open = make_local("ws_open20", "Open old chat", 20, false, false);
    let _held = eva_harness::hold(&work_native, "ws_open20", "terminal").unwrap();

    // Old DB-only session (no `.jsonl` file), plus old waiting and starting sessions.
    let old20 = days_ago(20);
    there.sql(&format!(
        "INSERT INTO work_sessions (id,project_id,project_name,cwd,harness,status,title,created_at,updated_at)
         VALUES ('ws_db_old',NULL,'demo-repo','/home/user/demo-repo','claude','idle','Old claude session','{old20}','{old20}'),
                ('ws_wait20',NULL,'demo-repo','/home/user/demo-repo','eva','needs_you','Old waiting work','{old20}','{old20}'),
                ('ws_start20',NULL,'demo-repo','/home/user/demo-repo','eva','starting','Old starting work','{old20}','{old20}')"
    ));
    there.sql(&format!(
        "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at)
         VALUES ('ws_db_old', 1, 'user_message', '{{\"message\":\"unique_put_away_needle\"}}', '{old20}')"
    ));

    // Mark ws_unseen4 as backgrounded and unseen.
    std::fs::create_dir_all(data.join("terminal")).unwrap();
    std::fs::write(
        data.join("terminal/seen-background.json"),
        r#"{"seen":{},"backgrounded":{"ws_unseen4":1000}}"#,
    )
    .unwrap();

    let here = Here::of(&there.st, false).unwrap();
    let mine = read(&here, false).unwrap();
    let remote = super::super::all(&here).unwrap();
    let mine_ids: Vec<&str> = mine.rows.iter().map(|l| l.row.id.as_str()).collect();
    let remote_ids: Vec<&str> = remote.rows.iter().map(|r| r.id.as_str()).collect();

    // Auto-put-away sessions leave both local Mine and paired remote ChatsList, while `Mine.archived` turns true.
    assert!(mine.archived, "auto-put-away sessions must expose the archive section even with archived=0 in DB");
    for hidden in ["ws_old_chat", "ws_old_run4", "ws_db_old"] {
        assert!(!mine_ids.contains(&hidden), "{hidden} should be put away in Mine: {mine_ids:?}");
        assert!(!remote_ids.contains(&hidden), "{hidden} should be put away in remote ChatsList: {remote_ids:?}");
    }
    // Pinned, unseen finished, open-in-terminal, waiting, and starting sessions never vanish on either list.
    for kept in ["ws_unseen4", "ws_pinned20", "ws_open20", "ws_wait20", "ws_start20"] {
        assert!(mine_ids.contains(&kept), "{kept} vanished from Mine: {mine_ids:?}");
        assert!(remote_ids.contains(&kept), "{kept} vanished from remote ChatsList: {remote_ids:?}");
    }

    // Put-away sessions stay visible under Archive, report archived=true on get_session, and remain searchable.
    let archived_ids: Vec<String> = here.sessions.list_archived(50).unwrap().into_iter().map(|s| s.id).collect();
    for away in ["ws_old_chat", "ws_old_run4", "ws_db_old"] {
        assert!(archived_ids.contains(&away.to_string()), "{away} missing from list_archived: {archived_ids:?}");
        assert!(here.sessions.get_session(away).unwrap().archived, "{away} get_session must agree with archive");
    }
    let found = here.sessions.search_sessions("unique_put_away_needle").unwrap();
    assert_eq!(found.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["ws_db_old"]);

    // Marking the unseen run as seen moves it into Archive (3-day run threshold).
    let now_secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    eva_agent::chats::mark_seen(&unseen_file, now_secs).unwrap();
    assert!(!read(&here, false).unwrap().rows.iter().any(|l| l.row.id == "ws_unseen4"));
    assert!(here.sessions.list_archived(50).unwrap().iter().any(|s| s.id == "ws_unseen4"));

    // Restoring a DB-only put-away session brings it back consistently on Mine, remote, and get_session.
    let restored = here.sessions.archive_session("owner", "ws_db_old", false).unwrap();
    assert!(!restored.archived);
    assert!(read(&here, false).unwrap().rows.iter().any(|l| l.row.id == "ws_db_old"));
    assert!(super::super::all(&here).unwrap().rows.iter().any(|r| r.id == "ws_db_old"));
    assert!(!here.sessions.list_archived(50).unwrap().iter().any(|s| s.id == "ws_db_old"));

    // Explicitly archiving ws_db_old keeps it searchable and archived even under `chats.put_away_after = "never"`,
    // while auto-put-away sessions return to both local Mine and paired remote ChatsList.
    assert!(here.sessions.archive_session("owner", "ws_db_old", true).unwrap().archived);
    assert_eq!(here.sessions.search_sessions("unique_put_away_needle").unwrap().len(), 1);
    std::fs::write(data.join("settings.toml"), "[chats]\nput_away_after = \"never\"\n").unwrap();
    let mine_never = read(&here, false).unwrap();
    let remote_never = super::super::all(&here).unwrap();
    assert!(mine_never.archived, "explicitly archived session must keep archive visible under never");
    for back in ["ws_old_chat", "ws_old_run4", "ws_unseen4"] {
        assert!(mine_never.rows.iter().any(|l| l.row.id == back), "{back} did not return to Mine");
        assert!(remote_never.rows.iter().any(|r| r.id == back), "{back} did not return to remote ChatsList");
    }
    assert!(!mine_never.rows.iter().any(|l| l.row.id == "ws_db_old"));
    assert!(!remote_never.rows.iter().any(|r| r.id == "ws_db_old"));
}


#[tokio::test]
#[ignore]
async fn measure_10k_chats_200k_messages() {
    let there = there(vec![]);
    let mut conn = there.st.db.open_conn().unwrap();
    {
        let tx = conn.transaction().unwrap();
        {
            let mut ins_t = tx
                .prepare("INSERT INTO threads (id, dot_id, title, created_at, updated_at, project_id) VALUES (?1, 'eva', ?2, ?3, ?4, ?5)")
                .unwrap();
            let mut ins_m = tx
                .prepare("INSERT INTO messages (dot_id, thread_id, sender, model_used, content, created_at) VALUES ('eva', ?1, ?2, '', ?3, ?4)")
                .unwrap();
            for t in 0..10_000usize {
                let tid = format!("t_{t:05}");
                let day = (t / 400) + 1;
                let rem = t % 400;
                let hour = rem / 20;
                let min = (rem % 20) * 3;
                let base = format!("2026-01-{day:02}T{hour:02}:{min:02}:00Z");
                let updated = format!("2026-01-{day:02}T{hour:02}:{min:02}:19Z");
                let proj = (t % 5 == 0).then_some(there.project.as_str());
                ins_t.execute(rusqlite::params![&tid, format!("Chat {t}"), &base, &updated, proj]).unwrap();
                for m in 0..20usize {
                    let sender = if m % 2 == 0 { "user" } else { "assistant" };
                    let mts = format!("2026-01-{day:02}T{hour:02}:{min:02}:{m:02}Z");
                    ins_m.execute(rusqlite::params![&tid, sender, "Hello world", &mts]).unwrap();
                }
            }
        }
        tx.commit().unwrap();
    }
    drop(conn);
    let here = Here::of(&there.st, false).unwrap();
    let first = std::time::Instant::now();
    let got = read(&here, false).unwrap();
    let first_ms = first.elapsed().as_secs_f64() * 1000.0;
    assert_eq!((got.rows.len(), got.rows[0].row.id.as_str()), (SHOWN, "t_09999"));
    let mut times = Vec::new();
    for _ in 0..5 {
        let t0 = std::time::Instant::now();
        let got = read(&here, false).unwrap();
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(got.rows.len(), SHOWN);
    }
    times.sort_by(|a, b| a.total_cmp(b));
    eprintln!("BENCH_10K_200K_MS: first={first_ms:.2} median={:.2} runs={times:?}", times[2]);
}

#[test]
fn failed_run_in_the_sidebar_shows_the_reason_without_repeating_the_run_id() {
    let payload = serde_json::json!({"wb_run_id": "run-demo"});
    let title = crate::wb_plugin::workbench_card_title("failed", "run-demo", "demo-repo");
    let body = crate::wb_plugin::format_failure_card_body("run-demo", "demo-repo", "A test failed.");
    assert_eq!(card_lines("wb_failure", &title, &body, &payload), ("demo-repo · Run failed".into(), "A test failed."));
    assert_eq!(card_lines("wb_failure", "Run failed: run-demo", "Check the changes.", &payload), ("Run failed".into(), "Check the changes."));
    assert_eq!(card_lines("other", &title, "Review this.\nReason: detail", &payload), (title.clone(), "Review this."));
}

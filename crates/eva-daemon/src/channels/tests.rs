use super::*;
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
    routing::post,
    Json,
};
use serde_json::{json, Value};
use std::time::Duration;
use transport::{direct, receive, Clients, Incoming, Official};

#[derive(Default)]
struct Fixture {
    sent: Mutex<Vec<(String, String)>>,
    ready: Mutex<Vec<Value>>,
    menu: AtomicBool,
    checks: Mutex<usize>,
    pause_next: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}
impl Clients for Fixture {
    fn check(&self, l: &mut Link, _: &Keys) -> Result<()> {
        *self.checks.lock().unwrap() += 1;
        if l.kind == Kind::Telegram {
            l.bot_name = "ExampleBot".into();
        }
        Ok(())
    }
    fn updates(&self, _: &Keys, _: i64) -> Result<Value> {
        Ok(Value::Array(std::mem::take(
            &mut *self.ready.lock().unwrap(),
        )))
    }
    fn send(&self, l: &Link, _: &Keys, text: &str, current: &dyn Fn() -> bool) -> Result<()> {
        let delay = self.pause_next.lock().unwrap().take();
        if let Some(resume) = delay {
            resume
                .recv_timeout(Duration::from_secs(60))
                .map_err(|_| "test send stopped")?;
        }
        if !current() {
            return Err("The connection changed.");
        }
        self.sent
            .lock()
            .unwrap()
            .push((l.peer.clone(), text.to_owned()));
        Ok(())
    }
    fn commands(&self, _: &Link, _: &Keys) -> Result<()> {
        self.menu.store(true, Ordering::Release);
        Ok(())
    }
}
impl Fixture {
    fn last(&self) -> String {
        self.sent.lock().unwrap().last().unwrap().1.clone()
    }
    fn len(&self) -> usize {
        self.sent.lock().unwrap().len()
    }
}
fn fake_token() -> String {
    format!("12345:{}", "x".repeat(34))
}
fn telegram() -> Value {
    json!({"kind":"telegram","label":"Tablet","token":fake_token(),"confirm":true})
}
fn meta() -> Value {
    json!({
        "kind":"whatsapp","label":"Phone","token":"m".repeat(48),
        "verify_token":"v".repeat(32),"app_secret":"a".repeat(32),
        "owner_number":"+15550123456","phone_id":"22345","confirm":true,
    })
}
fn tg(id: i64, user: i64, text: &str) -> Value {
    json!({"update_id":id,"message":{"date":Utc::now().timestamp(),
        "chat":{"id":user,"type":"private"},"from":{"id":user,"is_bot":false},"text":text}})
}
fn body(id: &str, text: &str) -> Value {
    json!({"object":"whatsapp_business_account","entry":[{"changes":[{"field":"messages","value":{
        "messaging_product":"whatsapp","metadata":{"phone_number_id":"22345"},
        "messages":[{"id":id,"from":"15550123456","timestamp":Utc::now().timestamp().to_string(),
        "type":"text","text":{"body":text}}]
    }}]}]})
}
async fn eventually(mut ok: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(60), async {
        while !ok() {
            tokio::time::sleep(Duration::from_millis(12)).await;
        }
    })
    .await
    .expect("timed out waiting for fixture");
}
fn setup(tmp: &std::path::Path) -> (Hub, Arc<Fixture>) {
    let st = crate::tests::offline_state(&tmp.join("data"));
    let client = Arc::new(Fixture::default());
    (Hub::new(st, client.clone(), 0), client)
}
fn only(hub: &Hub) -> Arc<Session> {
    hub.links().values().next().unwrap().clone()
}
async fn remove(hub: &Hub, session: &Session) {
    let id = session.lock().link.id.clone();
    hub.apply(json!({"action":"disconnect","id":id}))
        .await
        .unwrap();
    assert!(session.closed());
}
async fn pair(hub: &Hub, client: &Fixture) -> Arc<Session> {
    hub.apply(telegram()).await.unwrap();
    assert!(phone_chat(&hub.st.db).is_none(), "nobody confirmed the chat yet");
    let session = only(hub);
    let account = &hub.report().unwrap()["accounts"][0];
    assert_eq!(account["state"], "pairing");
    let pair = account["pair_url"]
        .as_str()
        .unwrap()
        .strip_prefix("https://t.me/ExampleBot?start=")
        .unwrap();
    client
        .ready
        .lock()
        .unwrap()
        .push(tg(1, 1111, &format!("/start {pair}")));
    eventually(|| {
        session
            .lock()
            .pair
            .as_ref()
            .is_some_and(|p| p.candidate == "1111")
    })
    .await;
    let id = session.lock().link.id.clone();
    let pending = hub.report().unwrap();
    assert!(!pending.to_string().contains(pair));
    assert_eq!(pending["accounts"][0]["state"], "confirm");
    assert!(hub
        .apply(json!({"action":"approve","id":id,"peer_hint":"2222"}))
        .await
        .is_err());
    receive(hub, &session, direct(&tg(2, 1111, "not yet")).unwrap())
        .await
        .unwrap();
    assert_eq!(client.len(), 0);
    hub.apply(json!({"action":"approve","id":id,"peer_hint":"1111"}))
        .await
        .unwrap();
    assert_eq!(hub.report().unwrap()["accounts"][0]["state"], "ready");
    eventually(|| client.menu.load(Ordering::Acquire)).await;
    session
}

#[tokio::test]
async fn pair_then_receive_only_private_messages_once_and_forget_without_losing_chat() {
    let tmp = tempfile::tempdir().unwrap();
    let (h, c) = setup(tmp.path());
    let session = pair(&h, &c).await;
    let l = session.lock().link.clone();
    assert!(l.key(&h.st.db).is_ok());
    let (bot, chat) = phone_chat(&h.st.db).unwrap();
    assert_eq!((bot.bot_number(), chat, has_phone_chat(&h.st.db)), (Some("12345"), 1111, true));
    assert_eq!(h.links().len(), 1);
    let report = h.report().unwrap().to_string();
    assert!(!report.contains(&fake_token()));
    assert!(!report.contains("pair_url"));
    assert!(!std::fs::read(h.st.db.data_dir().join("eva.db"))
        .unwrap()
        .windows(fake_token().len())
        .any(|w| w == fake_token().as_bytes()));
    let mut group = tg(3, 1111, "/new");
    group["message"]["chat"]["type"] = json!("group");
    let mut forward = tg(4, 1111, "/new");
    forward["message"]["forward_origin"] = json!({"type":"channel"});
    let mut stale = tg(5, 1111, "/new");
    stale["message"]["date"] = json!(0);
    let mut bot = tg(6, 1111, "/new");
    bot["message"]["from"]["is_bot"] = json!(true);
    let mut mismatch = tg(7, 1111, "/new");
    mismatch["message"]["chat"]["id"] = json!(2222);
    assert!([&group, &forward, &bot, &mismatch]
        .iter()
        .all(|m| direct(m).is_none()));
    let good = tg(10, 1111, "/agent scout");
    c.ready.lock().unwrap().extend([
        group,
        forward,
        stale,
        bot,
        mismatch,
        tg(8, 2222, "/new"),
        good.clone(),
        good.clone(),
    ]);
    eventually(|| c.len() == 1).await;
    assert!(c.last().contains("Scout"));
    assert_eq!(h.st.db.list_threads("scout", 10).unwrap().len(), 1);
    for cmd in ["/level turbo", "/approve", "/desktop"] {
        let n = c.len();
        receive(&h, &session, direct(&tg(12 + n as i64, 1111, cmd)).unwrap())
            .await
            .unwrap();
        assert_eq!(c.len(), n + 1);
        assert!(c.last().contains("/help"));
    }
    let n = c.len();
    let input = format!("test {}{}", "sk-", "z".repeat(48));
    receive(&h, &session, direct(&tg(18, 1111, &input)).unwrap())
        .await
        .unwrap();
    eventually(|| c.len() > n && session.lock().active.is_none()).await;
    let key = crate::typed_keys::tests::made_up_brave_key();
    receive(&h, &session, direct(&tg(19, 1111, &format!("add brave with api key {key}"))).unwrap()).await.unwrap();
    eventually(|| session.lock().active.is_none()).await;
    let told = |value: &str| c.sent.lock().unwrap().iter().any(|(_, text)| text.contains(value));
    assert!(!told(&input[5..]) && !told(&key));
    // Both were asked with a placeholder, and neither value is on the disk.
    let threads = h.st.db.list_threads("scout", 10).unwrap();
    let saved = h.st.db.list_messages_for_thread("scout", &threads[0].id, 50).unwrap();
    let asked: Vec<_> = saved.iter().filter(|m| m.sender == "user").map(|m| m.content.as_str()).collect();
    assert!(asked.len() == 2 && asked.iter().all(|text| text.ends_with(":L$$")), "{asked:?}");
    // With hiding switched off a secret does not leave the phone's chat at all.
    let off = crate::secrets::SecretsConfig { mode: crate::secrets::SecretsMode::Off, restore_in_tools: false };
    crate::secrets::write_secrets_config(&h.st.db, &off).unwrap();
    receive(&h, &session, direct(&tg(20, 1111, &input)).unwrap()).await.unwrap();
    assert!(c.last().contains("credential") && !c.last().contains(&input[5..]));
    assert!(session.lock().active.is_none());
    session.close();
    let (fresh, client) = setup(tmp.path());
    fresh.restore().unwrap();
    let same = only(&fresh);
    assert_eq!(same.lock().link.peer, l.peer);
    receive(&fresh, &same, direct(&good).unwrap())
        .await
        .unwrap();
    assert_eq!(client.len(), 0);
    receive(&fresh, &same, direct(&tg(21, 1111, "/where")).unwrap())
        .await
        .unwrap();
    assert!(client.last().contains("Scout"));
    remove(&fresh, &same).await;
    assert!(l.key(&fresh.st.db).is_err() && !has_phone_chat(&fresh.st.db));
    assert!(fresh.read().unwrap().is_empty());
    assert_eq!(fresh.st.db.list_threads("scout", 10).unwrap().len(), 1);
    receive(&fresh, &same, direct(&tg(22, 1111, "/new")).unwrap())
        .await
        .unwrap();
    assert_eq!(client.len(), 1);
    assert!(client.sent.lock().unwrap().iter().all(|(p, _)| p == "1111"));
}

#[tokio::test]
async fn existing_telegram_projects_share_one_receiver_without_replacing_bot_commands() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut h, c) = setup(tmp.path());
    let p = conversation::tests::project(&h.st.db, &tmp.path().join("Sample"), "Sample");
    let edit = json!({"action":"existing","confirm":true,"expected_peer":"1111",
        "expected_bot":"12345","project_ids":[p]});
    assert!(h.apply(edit.clone()).await.is_err());
    let cfg = &mut Arc::make_mut(&mut h.st.cfg).telegram;
    cfg.enabled = true;
    cfg.allowed_user_ids = vec![1111, 2222];
    cfg.owner_chat_id = 1111;
    cfg.bot_username = "@ExampleBot".into();
    assert!(h.report().unwrap()["existing_telegram"].is_null());
    h.existing_id = Some("12345".into());
    let info = h.report().unwrap()["existing_telegram"].clone();
    assert_eq!(info["peer_hint"], "1111");
    assert_eq!(info["bot_name"], "ExampleBot");
    assert_eq!(info["bot_id"], "12345");
    assert!(
        h.existing_message(&tg(30, 1111, "/chat /projects"), Some("12345"))
            .await
    );
    assert_eq!(c.len(), 0);
    for (field, wrong) in [
        ("expected_peer", json!("2222")),
        ("expected_bot", json!("12346")),
        ("confirm", json!(false)),
        ("project_ids", json!(["absent"])),
        ("token", json!(fake_token())),
    ] {
        let mut bad = edit.clone();
        bad[field] = wrong;
        assert!(h.apply(bad).await.is_err());
    }
    h.apply(edit.clone()).await.unwrap();
    assert!(h.apply(edit.clone()).await.is_err());
    assert!(h.apply(telegram()).await.is_err());
    let account = h.report().unwrap()["accounts"][0].clone();
    assert_eq!(account["state"], "ready");
    assert_eq!(account["existing"], true);
    let s = only(&h);
    let l = s.lock().link.clone();
    assert!(l.existing);
    assert!(crate::local::connection_vault(&h.st.db)
        .get(eva_plugins::VAULT_SERVICE, &l.vault_slot())
        .unwrap()
        .is_none());
    assert_eq!(*c.checks.lock().unwrap(), 0);
    assert!(!c.menu.load(Ordering::Acquire));
    for cmd in [
        "/start",
        "/help",
        "/status",
        "/runs",
        "/watch",
        "/stop",
        "/approve 1",
        "/wb example",
        "just a question",
        "/chatroom",
    ] {
        assert!(
            !h.existing_message(&tg(31, 1111, cmd), Some("12345")).await,
            "{cmd}"
        );
    }
    let mut group = tg(32, 1111, "/chat /help");
    group["message"]["chat"]["type"] = json!("group");
    let mut fwd = tg(33, 1111, "/new");
    fwd["message"]["forward_origin"] = json!({"type":"user"});
    for denied in [
        group,
        fwd,
        tg(34, 2222, "/agent scout"),
        tg(35, 1111, "/chat@OtherBot /agents"),
    ] {
        assert!(h.existing_message(&denied, Some("12345")).await);
    }
    assert!(
        h.existing_message(&tg(36, 1111, "/chat"), Some("54321"))
            .await
    );
    assert_eq!(c.len(), 0);
    for (i, (cmd, contains)) in [
        ("/chat@ExampleBot", "/chat /stop"),
        ("/projects", "Sample"),
        ("/project Sample", "/chat "),
        ("/agent scout", "Scout"),
        ("/chat /where", "Sample"),
        ("/chat /help", "/chat /watch"),
        ("/chat /watch", "Edit projects"),
        ("/chat /approve 1", "No message was sent to a model."),
        ("/chat /stop", "Nothing"),
        ("/chats", "current"),
    ]
    .into_iter()
    .enumerate()
    {
        let msg = tg(40 + i as i64, 1111, cmd);
        for _ in 0..2 {
            assert!(h.existing_message(&msg, Some("12345")).await);
        }
        assert_eq!(c.len(), i + 1, "{cmd}");
        assert!(c.last().contains(contains), "{cmd} {}", c.last());
    }
    assert!(c.sent.lock().unwrap().iter().all(|(p, _)| p == "1111"));
    let replies = c.len();
    s.close();
    for change in ["disabled", "owner", "allowlist", "bot", "ok"] {
        let mut fresh = Hub::new(h.st.clone(), c.clone(), 0);
        fresh.existing_id = h.existing_id.clone();
        let cfg = &mut Arc::make_mut(&mut fresh.st.cfg).telegram;
        match change {
            "disabled" => cfg.enabled = false,
            "owner" => cfg.owner_chat_id = 2222,
            "allowlist" => cfg.allowed_user_ids = vec![2222],
            "bot" => fresh.existing_id = Some("54321".into()),
            _ => (),
        }
        fresh.restore().unwrap();
        let active = change == "ok";
        assert_eq!(
            fresh.report().unwrap()["accounts"][0]["state"],
            if active { "ready" } else { "offline" }
        );
        assert!(
            fresh
                .existing_message(&tg(54, 1111, "/where"), Some("12345"))
                .await
        );
        assert_eq!(c.len(), replies + usize::from(active));
        if active {
            assert!(c.last().contains("Scout"));
            remove(&fresh, &only(&fresh)).await;
            assert!(fresh.report().unwrap()["legacy_telegram"]
                .as_bool()
                .unwrap());
        }
    }
}

#[tokio::test]
async fn phone_watch_is_opt_in_read_only_and_limited_to_the_selected_project() {
    let tmp = tempfile::tempdir().unwrap();
    let (h, c) = setup(tmp.path());
    let p = conversation::tests::project(&h.st.db, &tmp.path().join("one"), "Sample");
    let q = conversation::tests::project(&h.st.db, &tmp.path().join("two"), "Other");
    let s = pair(&h, &c).await;
    let id = s.lock().link.id.clone();
    let ask = |n, t| direct(&tg(n, 1111, t)).unwrap();
    let edit = |old: Value, next: Value, before: bool, show: bool| {
        json!({"action":"projects","id":id,
        "expected_project_ids":old,"project_ids":next,"expected_show_progress":before, "show_progress":show})
    };
    receive(&h, &s, ask(200, "/watch")).await.unwrap();
    assert!(c.last().contains("Edit projects"), "{}", c.last());
    h.apply(edit(json!([]), json!([p]), false, true))
        .await
        .unwrap();
    assert_eq!(h.report().unwrap()["accounts"][0]["show_progress"], true);
    assert!(h.read().unwrap()[0].show_progress);
    receive(&h, &s, ask(201, "/watch")).await.unwrap();
    assert!(c.last().contains("/project"));
    receive(&h, &s, ask(202, "/project Sample")).await.unwrap();
    let conn = h.st.db.open_conn().unwrap();
    for (i, (project, status, ended)) in [
        (&p, "starting", None),
        (&p, "running", None),
        (&p, "needs_you", None),
        (&p, "idle", None),
        (&p, "running", Some("yesterday")),
        (&p, "ended", None),
        (&q, "needs_you", None),
    ]
    .into_iter()
    .enumerate()
    {
        conn.execute("INSERT INTO work_sessions (id, project_id, cwd, harness, title, status, created_at, updated_at, ended_at)
            VALUES (?1, ?2, '/private', 'agent', 'Unshared title', ?3, 'a', 'b', ?4)",
            rusqlite::params![format!("s{i}"),project,status,ended]).unwrap();
    }
    let busy = eva_harness::Cancel::new();
    s.lock().active = Some(busy.clone());
    receive(&h, &s, ask(203, "/watch")).await.unwrap();
    assert_eq!(
        c.last(),
        "Work · 2 running · 1 waiting · 1 ready\nFactory · No list since Eva started"
    );
    assert!(!busy.is_stopped());
    receive(&h, &s, ask(204, "/watch Other")).await.unwrap();
    assert!(c.last().contains("No message was sent"));
    assert!(h
        .apply(edit(json!([p]), json!([p]), false, false))
        .await
        .is_err());
    let previous = s.lock().link.clone();
    h.apply(edit(json!([p]), json!([p]), true, false))
        .await
        .unwrap();
    assert!(busy.is_stopped());
    s.lock().active = None;
    let count = c.len();
    transport::reply(h.clone(), s.clone(), previous, "Dropped".into()).await;
    assert_eq!(c.len(), count);
    receive(&h, &s, ask(205, "/watch")).await.unwrap();
    assert!(c.last().contains("Edit projects"));
    h.apply(edit(json!([p]), json!([]), false, true))
        .await
        .unwrap();
    assert_eq!(h.report().unwrap()["accounts"][0]["show_progress"], false);
    assert!(!h.read().unwrap()[0].show_progress);
    remove(&h, &s).await;
}

#[tokio::test]
async fn paired_project_changes_keep_the_bot_and_reject_stale_forms_and_previous_chats() {
    let tmp = tempfile::tempdir().unwrap();
    let (h, c) = setup(tmp.path());
    let dir = tmp.path().join("Small");
    let p = conversation::tests::project(&h.st.db, &dir, "Sample");
    let q = conversation::tests::project(&h.st.db, &tmp.path().join("Other"), "Other");
    let s = pair(&h, &c).await;
    let id = s.lock().link.id.clone();
    let edit = |old: Value, next: Value| json!({"action":"projects","id":id,"expected_project_ids":old,"project_ids":next});
    for new in [json!(["absent"]), json!([p, p]), json!([p, q, "absent"])] {
        assert!(h.apply(edit(json!([]), new)).await.is_err());
    }
    assert!(h
        .apply(json!({"action":"projects","id":id,"project_ids":[p]}))
        .await
        .is_err());
    h.apply(edit(json!([]), json!([p]))).await.unwrap();
    let old = s.lock().link.clone();
    assert!(h.apply(edit(json!([]), json!([q]))).await.is_err());
    assert_eq!(h.read().unwrap()[0].project_ids, vec![p.clone()]);
    assert!(old.key(&h.st.db).is_ok());
    let ask = |n, t| direct(&tg(n, 1111, t)).unwrap();
    receive(&h, &s, ask(100, "/project Sample")).await.unwrap();
    assert!(c.last().contains("Sample"));
    let busy = eva_harness::Cancel::new();
    s.lock().active = Some(busy.clone());
    h.apply(edit(json!([p]), json!([q]))).await.unwrap();
    assert!(busy.is_stopped() && !busy.is_by_person());
    s.lock().active = None;
    let n = c.len();
    transport::reply(h.clone(), s.clone(), old.clone(), "Dropped".into()).await;
    assert_eq!(c.len(), n);
    // Restoring the same project list cannot revive a pending reply.
    h.apply(edit(json!([q]), json!([p]))).await.unwrap();
    transport::reply(h.clone(), s.clone(), old, "Dropped again".into()).await;
    assert_eq!(
        c.len(),
        n,
        "a prior scope's reply was delivered after relinking"
    );
    h.apply(edit(json!([p]), json!([q]))).await.unwrap();
    receive(&h, &s, ask(101, "/where")).await.unwrap();
    assert!(!c.last().contains("Sample"));
    receive(&h, &s, ask(102, "/project Other")).await.unwrap();
    assert!(c.last().contains("Other"));
    assert_eq!(*c.checks.lock().unwrap(), 1);
    assert_eq!(h.read().unwrap()[0].project_ids, vec![q.clone()]);
    h.apply(edit(json!([q]), json!([]))).await.unwrap();
    receive(&h, &s, ask(103, "/projects")).await.unwrap();
    assert!(c.last().contains("No linked projects"));
    remove(&h, &s).await;
}

#[tokio::test]
async fn malformed_or_duplicated_setup_never_overwrites_a_connection_or_registers_a_second_poller()
{
    let tmp = tempfile::tempdir().unwrap();
    let (mut h, c) = setup(tmp.path());
    for (field, val) in [
        ("token", json!("bad value")),
        ("owner_number", json!("123")),
        ("api_base", json!("https://example.com")),
        ("project_ids", json!(["absent"])),
        ("label", json!("")),
        ("confirm", json!(false)),
        ("action", json!("allow")),
    ] {
        let mut f = telegram();
        f[field] = val;
        assert!(h.apply(f).await.is_err(), "{field}");
    }
    for field in ["app_secret", "verify_token", "token"] {
        let mut f = meta();
        f[field] = json!("c".repeat(25));
        f["label"] = json!(format!("Phone {}", "c".repeat(25)));
        assert!(
            h.apply(f).await.is_err(),
            "secret interpolated into label: {field}"
        );
    }
    let mut f = telegram();
    f["label"] = json!(fake_token());
    assert!(h.apply(f).await.is_err());
    for (field, val) in [
        ("owner_number", "++11234567"),
        ("verify_token", "short"),
        ("phone_id", "id/123"),
        ("app_secret", ""),
    ] {
        let mut f = meta();
        f[field] = json!(val);
        assert!(h.apply(f).await.is_err());
    }
    Arc::make_mut(&mut h.st.cfg).telegram.enabled = true;
    assert!(h.apply(telegram()).await.is_err());
    Arc::make_mut(&mut h.st.cfg).telegram.enabled = false;
    assert_eq!(*c.checks.lock().unwrap(), 0);
    let (first, second) = tokio::join!(h.apply(telegram()), h.apply(telegram()));
    assert_ne!(first.is_ok(), second.is_ok());
    assert_eq!(*c.checks.lock().unwrap(), 1);
    let session = only(&h);
    let id = session.lock().link.id.clone();
    session.lock().link.created -= PAIR_SECONDS + 1;
    assert!(h
        .apply(json!({"action":"approve","id":id,"peer_hint":"123"}))
        .await
        .is_err());
    assert_eq!(h.report().unwrap()["accounts"][0]["state"], "expired");
    let (restart, _) = setup(tmp.path());
    restart.restore().unwrap();
    assert_eq!(restart.report().unwrap()["accounts"][0]["state"], "expired");
    session.close();
    remove(&restart, &only(&restart)).await;
}

async fn serve(app: Router) -> (String, tokio::task::JoinHandle<()>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let job = tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (url, job)
}

async fn fetch(
    url: String,
    key: Option<String>,
    signed: Option<(String, String)>,
) -> (u16, String) {
    tokio::task::spawn_blocking(move || {
        let c = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(60))
            .redirects(0)
            .build();
        let data = if let Some((sig, body)) = signed {
            c.post(&url)
                .set("X-Hub-Signature-256", &sig)
                .set("Content-Type", "application/json")
                .send_string(&body)
        } else {
            let mut r = c.get(&url);
            if let Some(k) = key {
                r = r.set("Authorization", &format!("Bearer {k}"));
            }
            r.call()
        };
        match data {
            Ok(r) => (r.status(), r.into_string().unwrap()),
            Err(ureq::Error::Status(n, r)) => (n, r.into_string().unwrap_or_default()),
            Err(_) => panic!("mock HTTP transport failed"),
        }
    })
    .await
    .unwrap()
}
fn signed(data: &Value) -> (String, String) {
    let body = data.to_string();
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, "a".repeat(32).as_bytes());
    let sig = ring::hmac::sign(&key, body.as_bytes());
    let raw = sig
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    (format!("sha256={raw}"), body)
}

#[tokio::test]
async fn whatsapp_recovers_after_a_busy_port_without_clearing_account_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut h, _) = setup(tmp.path());
    h.apply(meta()).await.unwrap();
    let session = only(&h);
    let id = session.lock().link.id.clone();
    let state = |h: &Hub| h.report().unwrap()["accounts"][0]["state"].clone();

    // A port conflict while restoring a saved account must not mark its key as bad.
    h.listener
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send_replace(true);
    let occupied = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.port = occupied.local_addr().unwrap().port();
    assert!(h.ensure_listener().await.is_err());
    assert_eq!(state(&h), "offline");
    drop(occupied);
    h.ensure_listener().await.unwrap();
    assert_eq!(state(&h), "checking");
    let request = signed(&body("after-recovery", "/where"));
    assert_eq!(fetch(h.webhook_url(&id), None, Some(request)).await.0, 200);
    assert_eq!(state(&h), "ready");

    session.lock().offline = true;
    h.listener
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send_replace(true);
    h.port = 0;
    h.ensure_listener().await.unwrap();
    assert_eq!(state(&h), "offline");
    remove(&h, &session).await;
}

#[tokio::test]
async fn whatsapp_has_a_separate_signed_receiver_for_one_number_and_an_unchanged_private_dashboard()
{
    let tmp = tempfile::tempdir().unwrap();
    let (h, c) = setup(tmp.path());
    h.apply(meta()).await.unwrap();
    let session = only(&h);
    let id = session.lock().link.id.clone();
    let report = h.report().unwrap();
    assert_eq!(report["accounts"][0]["peer_hint"], "•••3456");
    for key in ["token", "verify_token", "app_secret", "owner_number"] {
        assert!(!report.to_string().contains(meta()[key].as_str().unwrap()));
    }
    let mut state = h.st.clone();
    let auth = state.api_bearer.as_deref().unwrap().to_owned();
    let (base, web) = serve(crate::build_router(state.clone())).await;
    let private = format!("{base}/api/local/channels");
    assert_eq!(fetch(private.clone(), None, None).await.0, 401);
    assert_eq!(
        fetch(private.clone(), Some(auth.clone()), None).await.0,
        200
    );
    Arc::make_mut(&mut state.cfg)
        .server
        .cf_access_allowed_emails = vec!["owner@example.com".into()];
    let (guarded, w2) = serve(crate::build_router(state)).await;
    assert_eq!(
        fetch(format!("{guarded}/api/local/channels"), Some(auth), None)
            .await
            .0,
        403
    );
    assert_ne!(
        fetch(format!("{base}/webhooks/whatsapp/{id}"), None, None)
            .await
            .0,
        200
    );
    let (wa, service) = serve(h.webhook()).await;
    assert_eq!(
        fetch(format!("{wa}/api/local/channels"), None, None)
            .await
            .0,
        404
    );
    let callback = format!("{wa}/webhooks/whatsapp/{id}");
    let query = format!("{callback}?hub.mode=subscribe&hub.challenge=177&hub.verify_token=");
    assert_eq!(fetch(format!("{query}wrong"), None, None).await.0, 403);
    assert_eq!(
        fetch(format!("{query}{}", "v".repeat(32)), None, None).await,
        (200, "177".to_string())
    );
    let value = body("m-1", "/projects");
    let (sig, raw) = signed(&value);
    assert_eq!(
        fetch(callback.clone(), None, Some(("bad".into(), raw.clone())))
            .await
            .0,
        403
    );
    assert_eq!(
        fetch(
            callback.clone(),
            None,
            Some((sig.clone(), format!("{raw} ")))
        )
        .await
        .0,
        403
    );
    assert_eq!(
        fetch(callback.clone(), None, Some((sig.clone(), raw.clone())))
            .await
            .0,
        200
    );
    eventually(|| c.len() == 1).await;
    assert!(c.last().contains("No linked projects"));
    for field in [
        "phone_number_id",
        "peer",
        "duplicate",
        "forwarded",
        "status",
        "stale",
    ] {
        let mut v = body(field, "/new");
        let el = &mut v["entry"][0]["changes"][0]["value"];
        match field {
            "phone_number_id" => el["metadata"]["phone_number_id"] = json!("987"),
            "peer" => el["messages"][0]["from"] = json!("15550123457"),
            "duplicate" => v = value.clone(),
            "forwarded" => el["messages"][0]["context"] = json!({"forwarded":true}),
            "status" => el["messages"][0]["type"] = json!("reaction"),
            _ => el["messages"][0]["timestamp"] = json!("0"),
        };
        assert_eq!(fetch(callback.clone(), None, Some(signed(&v))).await.0, 200);
        assert_eq!(c.len(), 1, "{field}");
    }
    for text in ["/level turbo", "/approve", "/desktop"] {
        let expected = c.len() + 1;
        assert_eq!(
            fetch(callback.clone(), None, Some(signed(&body(text, text))))
                .await
                .0,
            200
        );
        eventually(|| c.len() == expected).await;
        assert!(c.last().contains("/help"));
    }
    assert!(c
        .sent
        .lock()
        .unwrap()
        .iter()
        .all(|(p, _)| p == "15550123456"));
    assert_eq!(h.report().unwrap()["accounts"][0]["state"], "ready");
    remove(&h, &session).await;
    assert_eq!(fetch(callback.clone(), None, Some((sig, raw))).await.0, 403);
    assert!(h.listener.lock().unwrap().is_none());
    service.abort();
    web.abort();
    w2.abort();
}

#[tokio::test]
async fn slow_command_replies_do_not_hold_webhooks_or_reorder_the_owner_inbox() {
    let tmp = tempfile::tempdir().unwrap();
    let (h, c) = setup(tmp.path());
    h.apply(meta()).await.unwrap();
    let s = only(&h);
    let id = s.lock().link.id.clone();
    let (base, web) = serve(h.webhook()).await;
    let url = format!("{base}/webhooks/whatsapp/{id}");
    let (resume, wait) = std::sync::mpsc::channel();
    *c.pause_next.lock().unwrap() = Some(wait);
    let result = tokio::time::timeout(Duration::from_secs(2), async {
        for (msg, text) in [
            ("first", "/projects"),
            ("second", "/stop"),
            ("second", "/stop"),
        ] {
            assert_eq!(
                fetch(url.clone(), None, Some(signed(&body(msg, text))))
                    .await
                    .0,
                200
            );
        }
        eventually(|| c.pause_next.lock().unwrap().is_none()).await;
        assert_eq!(c.len(), 0, "a later command overtook an earlier one");
    })
    .await;
    let _ = resume.send(());
    result.expect("webhook ack waited for a provider send");
    eventually(|| c.len() == 2).await;
    {
        let sent = c.sent.lock().unwrap();
        assert!(sent[0].1.contains("No linked projects"));
        assert!(sent[1].1.contains("Nothing is running"));
    }
    remove(&h, &s).await;
    web.abort();
}

#[tokio::test]
async fn provider_transports_handle_actual_api_shapes_only_against_loopback() {
    let calls = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    async fn handler(
        State(calls): State<Arc<Mutex<Vec<(String, Value)>>>>,
        uri: Uri,
        headers: HeaderMap,
        data: Bytes,
    ) -> Json<Value> {
        let method = uri.path().split('/').next_back().unwrap_or("").to_string();
        let req = serde_json::from_slice::<Value>(&data).unwrap_or_default();
        calls.lock().unwrap().push((method.clone(), req.clone()));
        if !uri.path().contains("/bot") {
            assert_eq!(
                headers["authorization"],
                format!("Bearer {}", "m".repeat(48))
            );
        }
        Json(match method.as_str() {
            "getMe" => {
                json!({"ok":true,"result":{"is_bot":true,"id":12345,"username":"ExampleBot"}})
            }
            "getWebhookInfo" => json!({"ok":true,"result":{"url":""}}),
            "sendMessage" => json!({"ok":true,"result":{"message_id":77}}),
            "setMyCommands" => json!({"ok":true,"result":true}),
            "getUpdates" => json!({"ok":true,"result":[]}),
            "22345" => json!({"id":"22345"}),
            "messages" => json!({"messages":[{"id":"sent"}]}),
            _ => json!({"ok":false}),
        })
    }
    let app = Router::new()
        .route("/{*rest}", post(handler).get(handler))
        .with_state(calls.clone());
    let (url, task) = serve(app).await;
    let client = Official::mock(Box::leak(url.into_boxed_str()));
    tokio::task::spawn_blocking(move || {
        for kind in [Kind::Telegram, Kind::Whatsapp] {
            let mut l = Link {
                id: "test".into(),
                kind,
                label: "Label".into(),
                remote_id: "12345".into(),
                bot_name: String::new(),
                project_ids: vec![],
                show_progress: false,
                scope_revision: 0,
                created: 0,
                peer: "1111".into(),
                existing: false,
            };
            let mut keys = Keys {
                token: fake_token(),
                app_secret: String::new(),
                verify_token: String::new(),
            };
            if kind == Kind::Whatsapp {
                l.remote_id = "22345".into();
                l.peer = "15550123456".into();
                keys.token = "m".repeat(48);
            }
            client.check(&mut l, &keys).unwrap();
            client.commands(&l, &keys).unwrap();
            if kind == Kind::Telegram {
                client.updates(&keys, 42).unwrap();
            }
            client.send(&l, &keys, "<plain> & no link", &|| true).unwrap();
        }
    })
    .await
    .unwrap();
    let data = calls.lock().unwrap();
    assert_eq!(data.len(), 7);
    assert_eq!(data[2].1["scope"]["chat_id"], 1111);
    assert_eq!(data[3].1["offset"], 42);
    assert_eq!(data[4].1["chat_id"], 1111);
    assert!(data[4].1.get("parse_mode").is_none());
    assert_eq!(data[6].1["to"], "15550123456");
    assert_eq!(data[6].1["text"]["preview_url"], false);
    task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn shared_native_phone_chats_stream_only_text_through_the_selected_account() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut h, c) = setup(tmp.path());
    Arc::make_mut(&mut h.st.cfg).chat_engine = crate::config::ChatEngine::Harness;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let record = calls.clone();
    let (base, server) = serve(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| async move {
            let n = {
                let mut rows = record.lock().unwrap();
                rows.push(body);
                rows.len()
            };
            let frame = json!({"model":"sample","choices":[{"index":0,
            "delta":{"role":"assistant","content":format!("Answer {n}")},"finish_reason":"stop"}]});
            (
                [("content-type", "text/event-stream")],
                format!("data: {frame}\n\ndata: [DONE]\n\n"),
            )
        }),
    ))
    .await;
    let account = crate::local::SharedProviderRecord {
        account_id: None,
        id: format!("studio-{}", Uuid::new_v4().simple()),
        label: "Studio".into(),
        provider: "openai_compat".into(),
        base_url: format!("{base}/v1"),
        model: "sample".into(),
        reasoning_effort: "low".into(),
        vault_slot: String::new(),
        keyless: true,
        enabled: true,
        created_at: Utc::now().to_rfc3339(),
    };
    crate::local::save_shared_provider(&h.st.db, "user", &account, "", true, true).unwrap();
    let s = pair(&h, &c).await;
    for (i, text) in ["First question", "A follow-up"].into_iter().enumerate() {
        receive(&h, &s, direct(&tg(100 + i as i64, 1111, text)).unwrap())
            .await
            .unwrap();
        eventually(|| s.lock().active.is_none()).await;
        assert_eq!(c.last(), format!("Answer {}", i + 1));
    }
    {
        let log = calls.lock().unwrap();
        assert_eq!(log.len(), 2);
        for b in log.iter() {
            assert_eq!(b["stream"], true);
            assert_eq!(b["model"], "sample");
            assert_eq!(b["reasoning_effort"], "low");
            assert!(b
                .get("tools")
                .is_none_or(|t| t.as_array().unwrap().is_empty()));
            assert!(!b.to_string().contains(&tmp.path().display().to_string()));
        }
        let msgs = log[1]["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 4);
        assert_eq!(msgs[1]["content"], "First question");
        assert_eq!(msgs[2]["content"], "Answer 1");
        assert_eq!(msgs[3]["content"], "A follow-up");
    }
    // A changed default must not silently forward the previous messages.
    let mut next = account.clone();
    next.id = format!("spare-{}", Uuid::new_v4().simple());
    next.label = "Spare".into();
    crate::local::save_shared_provider(&h.st.db, "user", &next, "", true, true).unwrap();
    receive(&h, &s, direct(&tg(104, 1111, "Use original only")).unwrap())
        .await
        .unwrap();
    eventually(|| s.lock().active.is_none()).await;
    assert!(c.last().contains("/new"));
    assert_eq!(calls.lock().unwrap().len(), 2);
    remove(&h, &s).await;
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn phone_preset_selects_only_the_primary_and_never_redirects_history() {
    use eva_helpers::presets::{update, Change, Preset};
    let tmp = tempfile::tempdir().unwrap();
    let (mut h, c) = setup(tmp.path());
    let (base, calls) = crate::tests::spawn_scripted_openai_server(|path, _, _| {
        let payload = if path == "/health" {
            json!({"status":"ok"})
        } else {
            json!({"model":"lead","choices":[{"index":0,"message":{"role":"assistant",
                "content":"Text reply."},"finish_reason":"stop"}]})
        };
        (StatusCode::OK, "application/json", payload.to_string())
    }).await;
    let cfg = Arc::make_mut(&mut h.st.cfg);
    cfg.chat_engine = crate::config::ChatEngine::Harness;
    cfg.agents.clear();
    cfg.lanes = ["helper", "lead"].into_iter().map(|id| {
        crate::tests::make_openai_lane(id, id, &format!("{base}/v1"), id, false)
    }).collect();
    let preset = Preset {
        name: "daily".into(),
        primary: "lead".into(),
        worker: Some("helper".into()), routes: Default::default(),
    };
    let data = h.st.db.data_dir();
    update(&data, Change::Add { preset }, |_| Ok(())).unwrap();
    update(&data, Change::Use { name: "daily".into() }, |_| Ok(())).unwrap();
    let s = pair(&h, &c).await;
    for (i, question) in ["First question", "Follow-up", "Keep this here"].into_iter().enumerate() {
        if i == 2 {
            update(&data, Change::Clear, |_| Ok(())).unwrap();
        }
        receive(&h, &s, direct(&tg(100 + i as i64, 1111, question)).unwrap()).await.unwrap();
        eventually(|| s.lock().active.is_none()).await;
        if i < 2 {
            assert_eq!(c.last(), "Text reply.");
        } else {
            assert!(c.last().contains("/new"));
        }
    }
    let log = calls.lock().unwrap().clone();
    assert_eq!(log.len(), 2);
    assert!(log.iter().all(|request| request["model"] == "lead" && request.get("tools").is_none()));
    assert!(log[1].to_string().contains("First question"));
    // Even matching primary IDs do not put a pinned agent under the preset.
    // Clearing that preset must leave the agent's text-only history intact.
    let options = json!({"model": {"engine": "harness", "model": "lane:lead"}});
    h.st.db.open_conn().unwrap().execute(
        "INSERT OR REPLACE INTO agent_settings(dot_id,revision,profile_id,custom,archived,options)
         VALUES('eva',1,'',0,0,?1)",
        [options.to_string()],
    ).unwrap();
    update(&data, Change::Use { name: "daily".into() }, |_| Ok(())).unwrap();
    for (i, question) in ["/new", "Agent question", "Still here?"].into_iter().enumerate() {
        if i == 2 {
            update(&data, Change::Clear, |_| Ok(())).unwrap();
        }
        receive(&h, &s, direct(&tg(110 + i as i64, 1111, question)).unwrap()).await.unwrap();
        eventually(|| s.lock().active.is_none()).await;
    }
    let log = calls.lock().unwrap().clone();
    assert_eq!(log.len(), 4);
    assert!(log[3].to_string().contains("Agent question"));
    assert!(!log[3].to_string().contains("First question"));
    assert_eq!(log[3]["model"], "lead");
    remove(&h, &s).await;
}

// Cross the real HTTP parser, router, turn recorder, project sampler and SQL store.
// Only the two external dependencies (a chat platform and a model) are replaced.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn direct_text_uses_plan_only_metadata_and_preserves_chat_history_without_actions() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut h, c) = setup(tmp.path());
    let project = conversation::tests::project(&h.st.db, &tmp.path().join("orbit-files"), "Orbit");
    let other =
        conversation::tests::project(&h.st.db, &tmp.path().join("private-other"), "Sibling");
    std::fs::write(
        tmp.path().join("orbit-files").join("main.rs"),
        "fn main(){ /* FILE_BODY_NEVER_LEAVES */ }",
    )
    .unwrap();
    let (router,calls)=crate::tests::spawn_scripted_openai_server(|path,idx,_|{
        let text=if idx==0 { "First reply. \n\x60\x60\x60eva_action\n{\"action\":\"queue_draft\",\"title\":\"Ignore\",\"body\":\"Invalid\"}\n\x60\x60\x60" }
            else { "Second reply." };
        let payload=if path=="/health" {json!({"status":"ok"})}
        else {json!({"model":"sample","choices":[{"index":0,"message":{"role":"assistant","content":text},"finish_reason":"stop"}]})};
        (StatusCode::OK,"application/json",payload.to_string())
    }).await;
    let cfg = Arc::make_mut(&mut h.st.cfg);
    cfg.chat_engine = crate::config::ChatEngine::Harness;
    cfg.agents.clear();
    cfg.lanes = vec![crate::tests::make_openai_lane(
        "local",
        "Studio",
        &format!("{router}/v1"),
        "sample",
        false,
    )];
    let mut setup = meta();
    setup["project_ids"] = json!([project]);
    h.apply(setup).await.unwrap();
    let s = only(&h);
    let id = s.lock().link.id.clone();
    let (base, web) = serve(h.webhook()).await;
    let url = format!("{base}/webhooks/whatsapp/{id}");
    for (i, text) in [
        "/project Orbit",
        "Plan a better README",
        "Why?",
        "/new",
        "Same again?",
    ]
    .iter()
    .enumerate()
    {
        let n = c.len();
        assert_eq!(
            fetch(
                url.clone(),
                None,
                Some(signed(&body(&format!("t{i}"), text)))
            )
            .await
            .0,
            200
        );
        eventually(|| c.len() == n + 1 && s.lock().active.is_none()).await;
        assert!(
            c.last().contains(if text.starts_with('/') {
                "Orbit"
            } else {
                "reply."
            }),
            "{}",
            c.last()
        );
    }
    {
        let captured = calls.lock().unwrap();
        assert_eq!(captured.len(), 3);
        for req in captured.iter() {
            assert_eq!(req["max_tokens"], 8192);
            let prompt = req.to_string();
            assert!(
                prompt.contains("Orbit") && prompt.contains("Rust"),
                "no project summary"
            );
            assert!(req.get("tools").is_none());
            for withheld in [
                "FILE_BODY_NEVER_LEAVES",
                "orbit-files",
                "main.rs",
                "Sibling",
                &other,
                &tmp.path().display().to_string(),
                &id,
                "15550123456",
                "22345",
            ] {
                assert!(
                    !prompt.contains(withheld),
                    "unrelated data in model request"
                );
            }
        }
        assert!(captured[1].to_string().contains("better README"));
        assert!(!captured[2].to_string().contains("better README"));
    }
    assert!(h.st.db.list_approvals(100).unwrap().is_empty());
    assert_eq!(h.st.db.list_threads("eva", 10).unwrap().len(), 2);
    let n:i64=h.st.db.open_conn().unwrap().query_row(
       "SELECT COUNT(*) FROM messages WHERE sender='user' AND turn_outcome='done' AND route_plugins='[]'",
       [],|r|r.get(0)).unwrap();
    assert_eq!(n, 3);

    // A user viewing a phone chat might follow up on the desktop with material
    // they never shared with the messenger. No later DM may replay that content,
    // even if the desktop used the same route with no tools or changed back.
    let thread: String =
        h.st.db
            .open_conn()
            .unwrap()
            .query_row(
                "SELECT thread FROM messaging_chats WHERE link=?1 AND selected=1",
                [&id],
                |r| r.get(0),
            )
            .unwrap();
    let desktop =
        h.st.db
            .append_message_in_thread("eva", &thread, "assistant", "sample", "LOCAL_ONLY")
            .unwrap();
    // Use a real local thread write that would otherwise be included in turn history.
    assert!(desktop.id > 0);
    for (i, text) in ["What did we discuss?", "/new", "Can we start again?"]
        .iter()
        .enumerate()
    {
        let n = c.len();
        let data = body(&format!("local-{i}"), text);
        assert_eq!(fetch(url.clone(), None, Some(signed(&data))).await.0, 200);
        eventually(|| c.len() == n + 1 && s.lock().active.is_none()).await;
        if i == 0 {
            assert!(
                c.last().contains("/new"),
                "a phone reply continued the desktop chat"
            );
            assert_eq!(calls.lock().unwrap().len(), 3);
        }
    }
    let requests = calls.lock().unwrap().clone();
    assert_eq!(requests.len(), 4);
    assert!(!requests
        .iter()
        .any(|r| r.to_string().contains("LOCAL_ONLY")));
    web.abort();
    remove(&h, &s).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_only_targets_this_link_and_disconnect_discards_in_flight_replies() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut h, c) = setup(tmp.path());
    // Keep the response pending without blocking the runtime's network
    // worker. The cancellation handle may be released as soon as Stop lands.
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hold = gate.clone();
    let seen = calls.clone();
    let app = Router::new()
        .route("/health", get(|| async {Json(json!({"status":"ok"}))}))
        .route("/v1/chat/completions",post(move || {
            let hold=hold.clone();
            let seen=seen.clone();
            async move {
                seen.fetch_add(1,Ordering::SeqCst);
                hold.acquire().await.unwrap().forget();
                Json(json!({"model":"sample","choices":[
                    {"message":{"role":"assistant","content":"LATE_REPLY_SHOULD_BE_DROPPED"},"finish_reason":"stop"}]}))
            }
        }));
    let (router, service) = serve(app).await;
    let cfg = Arc::make_mut(&mut h.st.cfg);
    cfg.chat_engine = crate::config::ChatEngine::Classic;
    cfg.agents.clear();
    cfg.lanes = vec![crate::tests::make_openai_lane(
        "local",
        "Studio",
        &format!("{router}/v1"),
        "sample",
        false,
    )];
    let one = pair(&h, &c).await;
    h.apply(meta()).await.unwrap();
    let two = h
        .links()
        .values()
        .find(|s| s.lock().link.kind == Kind::Whatsapp)
        .unwrap()
        .clone();
    receive(&h, &one, direct(&tg(2, 1111, "Hello")).unwrap())
        .await
        .unwrap();
    eventually(|| calls.load(Ordering::SeqCst) == 1).await;
    let phone = || Incoming {
        id: "1".into(),
        peer: "15550123456".into(),
        sent: Utc::now().timestamp(),
        text: "/stop".into(),
    };
    let before = c.len();
    receive(&h, &two, phone()).await.unwrap();
    eventually(|| c.len() == before + 1).await;
    assert!(c.last().contains("Nothing is running"));
    let cancel = one.lock().active.clone().unwrap();
    assert!(!cancel.is_stopped());
    receive(&h, &one, direct(&tg(3, 1111, "/new")).unwrap())
        .await
        .unwrap();
    assert!(c.last().contains("still answering"));
    receive(&h, &one, direct(&tg(4, 1111, "/stop")).unwrap())
        .await
        .unwrap();
    assert!(cancel.is_stopped() && cancel.is_by_person());
    gate.add_permits(1);
    eventually(|| one.lock().active.is_none()).await;
    assert!(c.last().contains("Stopped"));
    let first = c.len();
    receive(
        &h,
        &two,
        Incoming {
            id: "new".into(),
            text: "Please plan again".into(),
            ..phone()
        },
    )
    .await
    .unwrap();
    eventually(|| calls.load(Ordering::SeqCst) == 2).await;
    remove(&h, &two).await;
    gate.add_permits(1);
    eventually(|| two.lock().active.is_none()).await;
    assert_eq!(c.len(), first);
    assert!(!c
        .sent
        .lock()
        .unwrap()
        .iter()
        .any(|(_, t)| t.contains("LATE_REPLY")));
    remove(&h, &one).await;
    service.abort();
}

#[tokio::test]
async fn terminal_and_browser_share_one_receiver_and_keep_their_own_access_checks() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut h, c) = setup(tmp.path());
    Arc::make_mut(&mut h.st.cfg).server.cf_access_allowed_emails = vec!["owner@example.com".into()];
    let auth = h.st.api_bearer.as_deref().unwrap().to_owned();
    let local = crate::local_router_with_channels(h.st.clone(), h.clone());
    let network = crate::build_router_with_channels(h.st.clone(), h.clone());
    let (local_url, socket) = serve(local).await;
    let (web_url, web) = serve(network).await;
    let here = format!("{local_url}/api/local/channels");
    let there = format!("{web_url}/api/local/channels");
    let url = here.clone();
    let (status, raw) = tokio::task::spawn_blocking(move || {
        let response = ureq::post(&url).send_json(telegram()).unwrap();
        assert_eq!(response.header("Cache-Control"), Some("no-store"));
        (response.status(), response.into_string().unwrap())
    }).await.unwrap();
    assert_eq!(status, 200);
    assert!(!raw.contains(&fake_token()));
    let response: Value = serde_json::from_str(&raw).unwrap();
    let id = response["accounts"][0]["id"].as_str().unwrap();
    assert_eq!(response["accounts"][0]["state"], "pairing");
    assert_eq!(fetch(there.clone(), None, None).await.0, 401);
    assert_eq!(fetch(there.clone(), Some(auth.clone()), None).await.0, 403);
    let account = tokio::task::spawn_blocking(move || {
        ureq::get(&there)
            .set("Authorization", &format!("Bearer {auth}"))
            .set("cf-access-authenticated-user-email", "owner@example.com")
            .call().unwrap().into_json::<Value>().unwrap()
    }).await.unwrap();
    assert_eq!(account["accounts"][0]["id"], id);
    assert_eq!(*c.checks.lock().unwrap(), 1);
    let session = only(&h);
    remove(&h, &session).await;
    let (status, raw) = fetch(here, None, None).await;
    assert_eq!(status, 200);
    assert_eq!(serde_json::from_str::<Value>(&raw).unwrap()["accounts"], json!([]));
    socket.abort();
    web.abort();
}

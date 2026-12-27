//! The whole answer of a routine goes to the phone chat, for a stand-in that plays Telegram.
use super::handing::Home;
use super::*;
use crate::telegram::{tests::FakeTelegramGuard, Tg};

const CHAT: i64 = 777;

fn sends(home: &Home, id: &str, on: bool) {
    home.db.open_conn().unwrap().execute("UPDATE custom_routines SET send_result=?2 WHERE id=?1", params![id, on]).unwrap();
}

/// A finished run of this routine.
fn ended(home: &Home, routine: &str, id: &str) -> CustomRoutineRun {
    let at = now_iso();
    let run = CustomRoutineRun {
        id: id.into(), routine_id: routine.into(), scheduled_for: None, trigger: None, started_at: at.clone(), finished_at: Some(at),
        outcome: "done".into(), summary: "Two mails.".into(), thread_id: String::new(), tools_used: Vec::new(), refused: Vec::new(), phone: String::new(),
    };
    insert_run(&home.db, &run, "Mail", None, 50).unwrap();
    run
}

fn told(home: &Home, run: &CustomRoutineRun) -> String {
    get_run(&home.db, &run.id).unwrap().phone
}

fn texts(telegram: &FakeTelegramGuard) -> Vec<String> {
    let calls = telegram.calls().into_iter().filter(|c| c["method"] == "sendMessage");
    calls.map(|c| {
        assert_eq!(c["body"]["chat_id"], CHAT);
        c["body"]["text"].as_str().unwrap().to_owned()
    }).collect()
}

#[test]
fn the_whole_answer_goes_to_the_phone_chat_once_and_without_secrets() {
    let telegram = FakeTelegramGuard::spawn();
    let home = Home::new(&[]);
    let mail = home.routine("Mail", None);
    let send = |run: &CustomRoutineRun, answer: &str| {
        let bot = Tg::new(&telegram.base_url, "test-token");
        deliver::send(&home.cfg, &home.db, run, answer, Utc::now(), || Some((bot, CHAT)));
    };
    let first = ended(&home, &mail, "r1");
    send(&first, "Two mails.");
    assert!(texts(&telegram).is_empty() && told(&home, &first).is_empty(), "it is off for a routine that nobody changed");

    sends(&home, &mail, true);
    let secret = format!("sk-{}", "z".repeat(48));
    let lines: Vec<String> = (0..300).map(|n| format!("- Mail number {n} waits for an answer.")).collect();
    let answer = format!("{}\nThe key is {secret}", lines.join("\n"));
    send(&first, &answer);
    let sent = texts(&telegram);
    assert!(sent.len() > 1 && sent[0].contains("<b>Mail</b>"), "{sent:?}");
    let all = sent.concat();
    assert!((0..300).all(|n| all.contains(&format!("Mail number {n} waits"))) && !all.contains(&secret));
    assert_eq!(told(&home, &first), "Sent to your phone chat");
    let log = home.db.list_audit(20).unwrap().into_iter().map(|e| format!("{e:?}")).filter(|e| e.contains("routine_answer_sent")).collect::<Vec<_>>();
    assert!(log.len() == 1 && log[0].contains("characters=") && !log[0].contains("waits"), "{log:?}");
    // The same run once more changes nothing.
    send(&first, &answer);
    assert_eq!(texts(&telegram).len(), sent.len());
    telegram.reset();

    let second = ended(&home, &mail, "r2");
    send(&second, "I looked at your mail.\n\nNothing new.");
    assert_eq!(texts(&telegram).len(), 1, "it says what it looked at");
    let third = ended(&home, &mail, "r3");
    send(&third, "Nothing new.");
    assert_eq!((texts(&telegram).len(), told(&home, &third).as_str()), (1, ""));
}

#[test]
fn the_run_says_why_its_answer_did_not_go_to_the_phone() {
    let telegram = FakeTelegramGuard::spawn();
    let home = Home::new(&[]);
    let mail = home.routine("Mail", None);
    sends(&home, &mail, true);
    let at = |time: &str| DateTime::parse_from_rfc3339(time).unwrap().to_utc();
    let try_it = |id: &str, now: DateTime<Utc>, base: Option<String>| {
        let mut cfg = EvaConfig::default();
        (cfg.telegram.quiet_hours_start_utc, cfg.telegram.quiet_hours_end_utc) = (Some(22), Some(6));
        let run = ended(&home, &mail, id);
        deliver::send(&cfg, &home.db, &run, "Two mails.", now, || base.map(|base| (Tg::new(&base, "test-token"), CHAT)));
        told(&home, &run)
    };
    let (night, day) = (at("2026-12-04T23:00:00Z"), at("2026-12-04T09:00:00Z"));
    assert_eq!(try_it("night", night, Some(telegram.base_url.clone())), "Not sent: quiet hours");
    assert_eq!(try_it("none", day, None), "Not sent: no Telegram chat is connected");
    // This address answers 404 to everything.
    assert_eq!(try_it("no", day, Some(format!("{}/elsewhere", telegram.base_url))), "Not sent: Telegram refused it");
    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    assert_eq!(try_it("away", day, Some(format!("http://{nobody}"))), "Not sent: Telegram did not answer");
    assert!(texts(&telegram).is_empty());

    // It takes the first message of a long answer and is gone for the second.
    let once = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let there = format!("http://{}", once.local_addr().unwrap());
    let answers = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut from, _) = once.accept().unwrap();
        drop(once);
        let (mut seen, mut some) = (Vec::new(), [0; 4096]);
        while !seen.ends_with(b"}") {
            let n = from.read(&mut some).unwrap();
            assert!(n > 0, "the message ended early");
            seen.extend_from_slice(&some[..n]);
        }
        let ok = r#"{"ok":true,"result":{"message_id":1}}"#;
        write!(from, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ok}", ok.len()).unwrap();
    });
    let run = ended(&home, &mail, "part");
    deliver::send(&home.cfg, &home.db, &run, &"One more mail waits.\n\n".repeat(400), day, || Some((Tg::new(&there, "test-token"), CHAT)));
    answers.join().unwrap();
    assert_eq!(told(&home, &run), "Sent in part: Telegram did not take the rest");
    let log = home.db.list_audit(20).unwrap().into_iter().map(|e| format!("{e:?}")).filter(|e| e.contains("routine_answer_sent")).collect::<Vec<_>>();
    assert!(log.len() == 1 && log[0].contains("sent=in part"), "{log:?}");

    // Eva stopped after the mark. Nobody knows whether it arrived, so it does not go out again.
    let run = ended(&home, &mail, "stopped");
    home.db.open_conn().unwrap().execute("UPDATE custom_routine_runs SET phone='Sending to your phone chat' WHERE id='stopped'", []).unwrap();
    recover(&home.db).unwrap();
    deliver::send(&home.cfg, &home.db, &run, "Two mails.", day, || Some((Tg::new(&telegram.base_url, "test-token"), CHAT)));
    assert_eq!(told(&home, &run), "Eva stopped while sending, so it may be missing in your phone chat");
    assert!(texts(&telegram).is_empty());
}

#[test]
fn only_runs_that_start_by_themselves_and_end_well_go_to_the_phone() {
    let home = Home::new(&["Two mails.", "Two mails.", "One more mail."]);
    let (source, mail) = (home.routine("Source", None), home.routine("Mail", None));
    let after = home.routine("After", Some(&source));
    for id in [&mail, &after] {
        sends(&home, id, true);
    }
    let settled = |run: &CustomRoutineRun| {
        home.free(&run.routine_id);
        for _ in 0..100 {
            let told = told(&home, run);
            if !told.is_empty() && !told.starts_with("Sending") {
                return told;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        String::new()
    };
    // The person started this one and reads it here.
    let by_hand = home.run(&mail);
    assert_eq!((by_hand.outcome.as_str(), settled(&by_hand).as_str()), ("done", ""));
    assert!(home.model.user(0).contains("If there is nothing worth telling them, answer only: Nothing new."));

    assert_eq!(home.run(&source).outcome, "done");
    assert!(!home.model.user(1).contains("phone chat"));
    let by_itself = home.tick().remove(0);
    assert_eq!((by_itself.outcome.as_str(), settled(&by_itself).as_str()), ("done", "Not sent: no Telegram chat is connected"));
}

#[tokio::test]
async fn only_the_person_at_this_computer_turns_the_phone_chat_on() {
    let home = Home::new(&[]);
    let state = CustomRoutinesState {
        cfg: Arc::clone(&home.cfg), db: home.db.clone(), clock: Arc::new(FakeClock::fixed(Utc::now(), 0, "UTC")), plugin_loader: None,
    };
    let body = |send: serde_json::Value| {
        let mut body = json!({"name": "Mail", "prompt": "Read my mail", "schedule": {"kind": "daily", "time": "09:00"}});
        if !send.is_null() {
            body["send_result"] = send;
        }
        Json(serde_json::from_value::<RoutineInput>(body).unwrap())
    };
    let from = |ip: [u8; 4]| {
        let mut headers = HeaderMap::new();
        for (name, value) in [("x-eva-agent", "active"), ("host", "127.0.0.1:4310"), ("origin", "http://127.0.0.1:4310"), ("sec-fetch-site", "same-origin")] {
            headers.insert(name, value.parse().unwrap());
        }
        (Some(Extension(ConnectInfo(SocketAddr::from((ip, 4000))))), headers)
    };
    let (here, phone) = ([127, 0, 0, 1], [192, 0, 2, 10]);
    let make = |ip, send| {
        let (peer, headers) = from(ip);
        api_create(State(state.clone()), peer, headers, body(send))
    };
    assert_eq!(make(phone, json!(true)).await.status(), StatusCode::FORBIDDEN);
    assert!(list_records(&home.db).unwrap().is_empty());
    assert_eq!(make(here, json!(null)).await.status(), StatusCode::CREATED);
    let id = list_records(&home.db).unwrap().remove(0).id;
    let on = || home.record(&id).send_result;
    let edit = |ip, send| {
        let (peer, headers) = from(ip);
        api_update(State(state.clone()), peer, headers, Path(id.clone()), body(send))
    };
    assert!(!on());
    let refused = edit(phone, json!(true)).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let said = axum::body::to_bytes(refused.into_body(), 10_000).await.unwrap();
    assert!(String::from_utf8_lossy(&said).contains("Only you, at the computer that runs Eva, can turn this on."));
    assert_eq!((edit(here, json!(true)).await.status(), on()), (StatusCode::OK, true));
    // What does not name the choice, or says it as it is, keeps it.
    assert_eq!((edit(phone, json!(null)).await.status(), on()), (StatusCode::OK, true));
    assert_eq!((edit(phone, json!(true)).await.status(), on()), (StatusCode::OK, true));
    // Less is always possible.
    assert_eq!((edit(phone, json!(false)).await.status(), on()), (StatusCode::OK, false));
    assert_eq!(edit(phone, json!(true)).await.status(), StatusCode::FORBIDDEN);
}

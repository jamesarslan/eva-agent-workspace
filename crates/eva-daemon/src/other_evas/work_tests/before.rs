//! This Eva and one of 0.25.0, in both directions. That one refuses every field, code and length
//! that it does not know.
use super::super::verbs::Refused;
use super::kit::{there, ticket};
use super::*;
use crate::work_sessions::PendingApproval;
use eva_machines::other_eva::work::Done;

/// The answers as 0.25.0 read them.
mod old {
    use serde::Deserialize;

    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Named {
        pub id: String,
        pub name: String,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    pub struct Options {
        pub projects: Vec<Named>,
        pub programs: Vec<Named>,
        pub presets: Vec<serde_json::Value>,
        pub folders: Vec<String>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    pub struct News {
        pub state: String,
        pub events: Vec<serde_json::Value>,
        pub waiting: Vec<Waiting>,
        pub number: u64,
        pub more: bool,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    pub struct Waiting {
        pub request: String,
        pub approval: bool,
        pub title: String,
        pub text: String,
        pub reason: String,
        pub folder: String,
        pub cut: bool,
        pub options: Vec<String>,
    }

    /// Longest step, and all of them in one answer.
    pub const STEP: usize = 10_000;
    pub const STEPS: usize = 40_000;
    pub const NO: [&str; 8] = ["gone", "still_open", "busy", "no_program", "no_folder", "changed", "not_shown", "failed"];
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_eva_of_0_25_0_can_read_what_it_asked_for() {
    let there = there(Vec::new());
    let id = there.started(1, "Hello").await.session;
    let ask = |body: Value| answer::received(there.st.clone(), body, true);

    let options = ask(json!({"do": "work_options", "below": null})).await;
    let options: old::Options = serde_json::from_value(options["answer"].clone()).unwrap_or_else(|e| panic!("{e}: {options}"));
    assert_eq!(options.projects, [old::Named { id: there.project.clone(), name: "demo-repo".into() }]);

    let start = json!({"do": "session_start", "ticket": ticket(2), "harness": "eva", "preset": "no-such-model",
        "project": there.project, "folder": null, "prompt": "Hello"});
    let no = ask(start).await["no"].clone();
    assert!(old::NO.contains(&no.as_str().unwrap_or_default()), "{no}");

    // Longer than it takes. It shows the beginning, and nobody can allow the rest unseen.
    let long = "echo step; ".repeat(1_500) + "rm -rf ../victim";
    let step = |n: usize| PendingApproval {
        request_id: format!("r{n}"), tool_name: "bash".into(), command: Some(long.clone()), detail: "Command: echo".into(), ..Default::default()
    };
    (0..6).for_each(|n| there.sessions().inject_test_pending_approval(&id, step(n)));
    let read = json!({"do": "session_read", "id": id, "after": 0, "wait": 0});
    let news = ask(read.clone()).await;
    let news: old::News = serde_json::from_value(news["answer"].clone()).unwrap();
    assert_eq!(news.waiting.len(), 6);
    let lengths: Vec<usize> = news.waiting.iter().map(|w| w.text.chars().count()).collect();
    assert!(lengths.iter().all(|n| *n <= old::STEP) && lengths.iter().sum::<usize>() <= old::STEPS + 10, "{lengths:?}");
    assert!(news.waiting.iter().all(|w| w.cut) && long.starts_with(news.waiting[0].text.trim_end_matches('…')));
    let allow = json!({"do": "session_answer", "id": id, "request": "r0", "answer": "allow"});
    assert_eq!(ask(allow.clone()).await, json!({"no": "not_shown"}));

    // An Eva of today says that it reads all of it.
    let today = |mut body: Value| {
        body["whole"] = json!(true);
        ask(body)
    };
    assert_eq!(today(json!({"do": "work_options", "below": null})).await["answer"]["projects"][0]["folder"], "~/demo-repo");
    let waiting = today(read).await["answer"]["waiting"].take();
    assert_eq!((&waiting[0]["text"], &waiting[0]["cut"]), (&json!(long), &json!(false)));
    // It saw all of the step. No agent waits behind this one, so nobody takes the yes.
    assert_eq!(today(allow).await, json!({"no": "failed"}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn this_eva_can_read_what_one_of_0_25_0_answers() {
    let (_dir, st) = eva();
    let fake = Arc::new(Fake::default());
    connect(&st, fake.clone());
    machines(&st.db.data_dir()).set_eva_seen(BOX, true).unwrap();
    let mut told = answer_with(&[], &[]);
    told.can = ["look", "work", "run"].map(String::from).to_vec();
    fake.overviews.lock().unwrap().push_back(Ok(told.clone()));
    let computers = Computers::of(&st.db);
    let m = computers.saved("gpu-box").unwrap();
    let work = |answer: Value, ask: Value| {
        fake.answers.lock().unwrap().push_back(Ok(json!({"ok": true, "answer": answer})));
        let ask: Work = serde_json::from_value(ask).unwrap();
        let (computers, m) = (computers.clone(), m.clone());
        async move { computers.work(&m, &ask, "local-owner").await }
    };
    let options = json!({"projects": [{"id": "p1", "name": "demo-repo"}], "programs": [{"id": "eva", "name": "Eva Native"}], "presets": [], "folders": []});
    let options_of = json!({"do": "work_options", "below": null});
    let done = work(options.clone(), options_of.clone()).await.expect("the projects of an older Eva");
    let Done::Options(options_there) = done else { panic!("{done:?}") };
    assert_eq!((options_there.projects[0].name.as_str(), options_there.no_sandbox), ("demo-repo", false));
    let sent = || fake.requests.lock().unwrap().last().cloned().unwrap();
    assert_eq!(sent(), options_of, "it refuses a word that it does not know");

    // It shortened the text of a file itself and did not say so.
    let step = |text: &str| json!({"request": "r1", "approval": true, "title": "Write .env", "text": text, "reason": "", "folder": "", "cut": false, "options": []});
    let waits = json!([step(".env\n\nFile contents (9000 bytes)\nKEY=1\n… (excerpt)"), step(".env\n\nFile contents (5 bytes)\nKEY=1")]);
    let read = json!({"do": "session_read", "id": "ws_1", "after": 0, "wait": 0});
    let news = json!({"state": "needs_you", "events": [], "waiting": waits, "number": 3, "more": false});
    let done = work(news.clone(), read.clone()).await.unwrap();
    let Done::News(seen) = done else { panic!("{done:?}") };
    assert_eq!(seen.waiting.iter().map(|w| w.cut).collect::<Vec<_>>(), [true, false]);

    // Something that nobody here knows yet: the versions are the reason.
    let refused: Refused = work(json!({"odd": 1}), options_of.clone()).await.unwrap_err();
    assert_eq!(refused.code, "unreadable");
    assert!(refused.text.contains("different versions") && refused.text.contains("update both"), "{}", refused.text);

    // After its update it is asked for today's answers, and its words are taken as they are.
    told.can.push("work_whole".into());
    fake.overviews.lock().unwrap().push_back(Ok(told));
    computers.ask(&m, false).await;
    let Done::News(seen) = work(news, read).await.unwrap() else { panic!() };
    assert_eq!((sent()["whole"].clone(), seen.waiting[0].cut), (json!(true), false));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_place_stays_compatible_with_0_27_0_in_both_directions() {
    // 1) Old 0.27.0 asker -> today's Eva: omits `project`, gets no project (never default), parses old Started.
    let there = there(vec![crate::harness_chat::tests::sse_text("Hello.")]);
    let mut opts = crate::agent_spaces::Options::default();
    opts.project = there.project.clone();
    there
        .st
        .db
        .open_conn()
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('eva',1,'',0,0,?1)",
            [serde_json::to_string(&opts).unwrap()],
        )
        .unwrap();
    let old_say = json!({"do": "chat_say", "ticket": ticket(1), "agent": "eva", "id": null, "text": "Hello"});
    let answered = answer::received(there.st.clone(), old_say, false).await;
    assert_eq!(answered["ok"], true, "{answered}");
    let session = answered["answer"]["session"].as_str().unwrap();
    assert_eq!(there.st.db.get_thread(session).unwrap().unwrap().project_id, None);

    // 2) Today's Eva -> old 0.27.0 Eva (has `chat`, no `chat_place`):
    //    - `chat_places` and `chat_say` with `project` are refused locally (too_old) and never sent.
    //    - `chat_say` without `project` is sent without the field so 0.27.0 accepts it.
    let (_dir, st) = eva();
    let fake = Arc::new(Fake::default());
    connect(&st, fake.clone());
    machines(&st.db.data_dir()).set_eva_seen(BOX, true).unwrap();
    let mut told = answer_with(&[], &[]);
    told.can = ["look", "work", "chat"].map(String::from).to_vec();
    fake.overviews.lock().unwrap().push_back(Ok(told));
    let computers = Computers::of(&st.db);
    let m = computers.saved("gpu-box").unwrap();

    let err = computers.work(&m, &Work::ChatPlaces { agent: "eva".into(), model: None }, "local-owner").await.unwrap_err();
    assert_eq!(err.code, "too_old");
    let with_place = Work::ChatSay {
        plan: false, seen_after: None, seen_project: None,
        model: None,
        ticket: ticket(2),
        agent: "eva".into(),
        id: None,
        text: "Hello".into(),
        project: Some("p1".into()),
    };
    let err = computers.work(&m, &with_place, "local-owner").await.unwrap_err();
    assert_eq!(err.code, "too_old");
    let attach = Work::ChatAttach { agent: "eva".into(), id: "c1".into(), project: "p1".into(), after: 1 };
    let err = computers.work(&m, &attach, "local-owner").await.unwrap_err();
    assert_eq!(err.code, "too_old");
    assert!(fake.requests.lock().unwrap().is_empty(), "never sent to 0.27.0");

    fake.answers.lock().unwrap().push_back(Ok(json!({"ok": true, "answer": {"session": "c1", "number": 0}})));
    let without_place = Work::ChatSay {
        plan: false, seen_after: None, seen_project: None,
        model: None,
        ticket: ticket(3),
        agent: "eva".into(),
        id: None,
        text: "Hello".into(),
        project: None,
    };
    computers.work(&m, &without_place, "local-owner").await.unwrap();
    let sent = fake.requests.lock().unwrap().pop().unwrap();
    assert!(sent.get("project").is_none() && sent.get("seen_project").is_none() && sent.get("seen_after").is_none() && sent.get("plan").is_none() && sent.get("model").is_none(), "0.27.0 refuses unknown fields: {sent}");
    let mut with_model = without_place;
    let Work::ChatSay { model, .. } = &mut with_model else { unreachable!() };
    *model = Some(eva_machines::other_eva::work::models::Choice { key: ticket(4), effort: "high".into(), reviewed: None });
    for ask in [Work::ModelMenu { agent: "eva".into(), id: None }, with_model] {
        let err = computers.work(&m, &ask, "local-owner").await.unwrap_err();
        assert_eq!(err.code, "too_old");
    }
    assert!(fake.requests.lock().unwrap().is_empty(), "never downgrade a model selection");
}

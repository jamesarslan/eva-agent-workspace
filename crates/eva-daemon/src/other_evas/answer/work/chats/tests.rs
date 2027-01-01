use crate::harness_chat::tests::{sse_tool_call, sse_text};
use crate::other_evas::answer::received;
use crate::other_evas::test_kit::audit;
use crate::other_evas::work_tests::kit::{there, ticket, There};
use eva_harness::{QuestionBatch, QuestionItem, QuestionOption};
use eva_machines::other_eva::work::{ChatPlaces, ChatWhy, Chats, Done, EventKind, News, No, Started, State, Work};
use serde_json::{json, Value};
use eva_machines::other_eva::work::models::{Choice, Menu};

impl There {
    async fn model_menu(&self, id: Option<&str>) -> Menu {
        let ask = Work::ModelMenu { agent: "eva".into(), id: id.map(Into::into) };
        let Done::Models(menu) = self.work(ask).await.unwrap() else { panic!("no model list") };
        menu
    }

    async fn list(&self, seen: Option<&str>, wait: u32) -> Chats {
        match self.work(Work::ChatsList { seen: seen.map(Into::into), wait }).await.unwrap() {
            Done::Chats(chats) => chats,
            other => panic!("{other:?}"),
        }
    }

    async fn say_in(&self, n: u8, id: Option<&str>, text: &str) -> Result<Started, No> {
        self.say_at(n, "eva", id, None, text).await
    }

    async fn say_at(&self, n: u8, agent: &str, id: Option<&str>, project: Option<&str>, text: &str) -> Result<Started, No> {
        let ask = Work::ChatSay {
            plan: false, seen_after: None, seen_project: None,
            model: None,
            ticket: ticket(n),
            agent: agent.into(),
            id: id.map(Into::into),
            text: text.into(),
            project: project.map(Into::into),
        };
        self.work(ask).await.map(|done| match done {
            Done::Started(started) => started,
            other => panic!("{other:?}"),
        })
    }

    async fn places_of(&self, agent: &str) -> Result<ChatPlaces, No> {
        self.work(Work::ChatPlaces { agent: agent.into(), model: None }).await.map(|done| match done {
            Done::ChatPlaces(places) => places,
            other => panic!("{other:?}"),
        })
    }

    async fn chat(&self, id: &str, after: u64, wait: u32) -> News {
        match self.work(Work::ChatRead { with_project: false, agent: "eva".into(), id: id.into(), after, wait, seen: None, before: None }).await.unwrap() {
            Done::News(news) => news,
            other => panic!("{other:?}"),
        }
    }

    /// Everything after the message, until the agent rests or somebody has to answer.
    async fn answered(&self, from: &Started) -> News {
        let mut news = self.chat(&from.session, from.number, 5).await;
        let mut events = news.events.clone();
        for _ in 0..20 {
            if !matches!(news.state, State::Running) && !news.more {
                return News { events, ..news };
            }
            news = self.chat(&from.session, news.number, 5).await;
            events.extend(news.events.clone());
        }
        panic!("no end: {news:?}");
    }

    async fn reply(&self, id: &str, request: &str, answer: &str) -> Result<Done, No> {
        self.work(Work::ChatAnswer { agent: "eva".into(), id: id.into(), request: request.into(), answer: answer.into() }).await
    }
}

fn words(news: &News) -> Vec<(EventKind, &str)> {
    news.events.iter().map(|e| (e.kind, e.text.as_str())).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_model_and_effort_are_resolved_by_the_computer_answering_the_chat() {
    let there = there(vec![sse_text("The usual model.")]);
    let (base_url, levels) = crate::fake_model::start_with_levels(None);
    let provider = crate::local::SharedProviderRecord {
        account_id: None, id: uuid::Uuid::new_v4().simple().to_string(), label: "Studio".into(),
        provider: "openai_compat".into(), model: "demo-model".into(), base_url, vault_slot: String::new(),
        reasoning_effort: String::new(), created_at: String::new(), keyless: true, enabled: true,
    };
    crate::local::save_shared_provider(&there.st.db, "owner", &provider, "", false, false).unwrap();
    let menu = there.model_menu(None).await;
    let wire = serde_json::to_string(&menu).unwrap();
    for private in [provider.id.as_str(), "http://", "vault_slot", "api_key"] {
        assert!(!wire.contains(private));
    }
    let row = &menu.accounts.iter().find(|a| a.name == "Studio").unwrap().models[0];
    assert!(row.efforts.iter().any(|e| e == "high"), "{row:?}");
    assert_eq!(row.default_effort, "high");
    let pick = Choice { key: row.id.clone(), effort: "high".into(), reviewed: None };
    let ask = |id: Option<&str>, choice| Work::ChatSay {
        plan: false, seen_after: None, seen_project: None,
        agent: "eva".into(), ticket: ticket(if id.is_some() { 13 } else { 12 }), id: id.map(Into::into),
        text: "Hello.".into(), project: None, model: Some(choice),
    };
    let bad = Choice { key: ticket(99), ..pick.clone() };
    assert_eq!(there.work(ask(None, bad)).await, Err(No::NoModel));
    let bad = Choice { effort: "unknown".into(), ..pick.clone() };
    assert_eq!(there.work(ask(None, bad)).await, Err(No::NoModel));
    assert!(there.list(None, 0).await.rows.is_empty());
    let Done::Started(started) = there.work(ask(None, pick.clone())).await.unwrap() else { panic!("no chat") };
    let news = there.answered(&started).await;
    assert_eq!(news.state, State::Idle, "{news:?}");
    assert!(there.asked.lock().unwrap().is_empty());
    assert_eq!(*levels.lock().unwrap(), [Some("high".into())]);
    let again = there.model_menu(Some(&started.session)).await;
    assert_eq!(again.current, Some(pick.clone()));
    assert_eq!(there.work(ask(None, pick.clone())).await.unwrap(), Done::Started(started.clone()));
    assert_eq!(levels.lock().unwrap().len(), 1);

    // Same chat, a different account. Stale or missing history consent cannot send.
    let id = Some(started.session.as_str());
    let other = menu.accounts.iter().find(|a| a.name == "This computer").unwrap();
    let next = Choice { key: other.models[0].id.clone(), effort: String::new(), reviewed: None };
    assert_eq!(there.work(ask(id, next.clone())).await, Err(No::Review));
    let old = Choice { reviewed: Some(news.number - 1), ..next.clone() };
    assert_eq!(there.work(ask(id, old)).await, Err(No::Busy));
    assert!(there.asked.lock().unwrap().is_empty());
    let confirmed = Choice { reviewed: Some(news.number), ..next.clone() };
    let Done::Started(second) = there.work(ask(id, confirmed)).await.unwrap() else { panic!("no chat") };
    assert_eq!(second.session, started.session);
    assert_eq!(there.answered(&second).await.state, State::Idle);
    assert_eq!(there.asked.lock().unwrap().len(), 1);
    assert_eq!(there.model_menu(id).await.current, Some(next));
    assert_eq!(levels.lock().unwrap().len(), 1);

    #[cfg(unix)]
    {
        let mut start = there.start(14, "Write a plan.");
        let Work::SessionStart { model, .. } = &mut start else { unreachable!() };
        *model = Some(pick);
        let Done::Started(session) = there.work(start).await.unwrap() else { panic!("no session") };
        let end = there.read_to_the_end(&session).await;
        assert_eq!(end.state, State::Idle, "{end:?}");
        assert_eq!(there.asked.lock().unwrap().len(), 1);
        assert_eq!(*levels.lock().unwrap(), [Some("high".into()), Some("high".into())]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_is_started_read_and_gone_on_with_from_another_computer() {
    let there = there(vec![sse_text("Hello from there."), sse_text("And again.")]);
    let empty = there.list(None, 0).await;
    assert!(empty.rows.is_empty());
    let waits = there.list(Some(&empty.mark), 20);
    let says = there.say_in(1, None, "Say hello.");
    let (heard, started) = tokio::join!(waits, says);
    let started = started.unwrap();
    assert_eq!(heard.rows[0].id, started.session, "the list says it without a further question");
    // The chat is there an instant before its name is.
    assert_eq!(heard.rows[0].agent, "eva");
    assert!(["New Chat", "Say hello."].contains(&heard.rows[0].title.as_str()), "{}", heard.rows[0].title);

    let news = there.answered(&started).await;
    assert_eq!(words(&news), [(EventKind::Person, "Say hello."), (EventKind::Answer, "Hello from there.")]);
    let whole = there.list(None, 0).await;
    assert_eq!(whole.rows[0].title, "Say hello.");
    let same = there.list(Some(&whole.mark), 0).await;
    assert_eq!((same.mark, same.rows.len()), (whole.mark, 0), "a list that is known does not travel again");
    // The same ticket once more is the same message.
    assert_eq!(there.say_in(1, None, "Say hello.").await.unwrap(), started);
    let again = there.say_in(2, Some(&started.session), "Once more.").await.unwrap();
    assert_eq!(words(&there.answered(&again).await), [(EventKind::Person, "Once more."), (EventKind::Answer, "And again.")]);
    let all = there.chat(&started.session, 0, 0).await;
    assert_eq!((all.events.len(), all.state, all.more), (4, State::Idle, false));
    assert_eq!(there.asked.lock().unwrap().len(), 2, "nothing twice");
    // The place in the list goes by the message, not by the answer.
    let messages = there.st.db.list_messages_for_thread("eva", &started.session, 10).unwrap();
    let last = messages.iter().rfind(|m| m.sender == "user").unwrap();
    assert_eq!(there.list(None, 0).await.rows[0].said, last.created_at);

    let log = audit(&there.st);
    assert!(log.contains("another-eva other_eva_work do=chat_say result=done"), "{log}");
    assert!(!log.contains("Say hello"), "the activity log has no message");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn why_the_last_question_has_no_answer_is_said_again_each_time() {
    let there = there(vec![sse_text("Hello from there.")]);
    let started = there.say_in(1, None, "Say hello.").await.unwrap();
    there.answered(&started).await;
    let asked = there.st.db.append_message_in_thread("eva", &started.session, "user", "", "And now?").unwrap();
    rusqlite::Connection::open(there.st.db.data_dir().join("eva.db")).unwrap().execute("UPDATE messages SET turn_outcome='interrupted' WHERE id=?1", [asked.id]).unwrap();
    let first = there.chat(&started.session, started.number, 0).await;
    let later = there.chat(&started.session, first.number, 0).await;
    assert_eq!((first.now.as_str(), later.now.as_str()), ("Eva was restarted before there was an answer.", first.now.as_str()));
    assert!(later.events.is_empty(), "the words come once: {later:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_asks_and_only_what_was_shown_whole_can_be_allowed() {
    let long = "x".repeat(100_000);
    let write = |name: &str, text: &str| sse_tool_call(name, "write_file", &json!({"path": "notes.txt", "content": text}).to_string());
    let there = there(vec![write("one", "Hello"), write("two", &long), sse_text("Done.")]);
    crate::approvals_exec::init_schema(&there.st.db).unwrap();
    let chat = there.st.db.create_thread_in_project("eva", "Notes", Some(&there.project)).unwrap().id;
    // "Allow everything" of the owner there does not count for a message from another computer.
    let from = there.say_in(1, Some(&chat), "Write the notes.").await.unwrap();
    let news = there.answered(&from).await;
    assert_eq!(news.state, State::NeedsYou, "{news:?}");
    let step = &news.waiting[0];
    assert!(step.approval && !step.cut && step.text.contains("Hello"), "{step:?}");
    let list = there.list(None, 0).await;
    assert_eq!((list.rows[0].state, list.needs_you), (State::NeedsYou, 1));
    assert_eq!(there.reply(&chat, &step.request, "yes").await, Err(No::Failed));
    assert_eq!(there.reply("another-chat", &step.request, "allow").await, Err(No::Gone));
    there.reply(&chat, &step.request, "allow").await.unwrap();
    assert_eq!(there.reply(&chat, &step.request, "allow").await, Err(No::Gone), "the first answer counts");

    let mut second = there.chat(&chat, news.number, 5).await;
    while second.waiting.is_empty() {
        second = there.chat(&chat, news.number, 5).await;
    }
    assert_eq!(std::fs::read_to_string(there.home.join("demo-repo/notes.txt")).unwrap(), "Hello");
    let step = &second.waiting[0];
    assert!(step.cut, "a file this long is not shown whole");
    assert_eq!(there.reply(&chat, &step.request, "allow").await, Err(No::NotShown));
    there.reply(&chat, &step.request, "deny").await.unwrap();
    let end = there.answered(&from).await;
    let said: Vec<_> = end.events.iter().rev().take(2).map(|e| e.text.as_str()).collect();
    assert_eq!(said, ["You said no to: write notes.txt", "Done."], "the no stands under the answer");
    assert_eq!(std::fs::read_to_string(there.home.join("demo-repo/notes.txt")).unwrap(), "Hello");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_there_and_another_eva_see_the_same_question_and_the_first_answer_counts() {
    let there = there(vec![sse_text("Hello.")]);
    let from = there.say_in(1, None, "Say hello.").await.unwrap();
    there.answered(&from).await;
    let option = |id: &str, label: &str| QuestionOption { id: id.into(), label: label.into(), description: None, recommended: false };
    let question = QuestionItem {
        id: "q1".into(), header: None, prompt: "Which color?".into(), options: vec![option("a", "Red"), option("b", "Blue")],
        multi_select: false, allow_other: true, placeholder: None,
    };
    let batch = || QuestionBatch { id: String::new(), title: Some("A color".into()), intro: None, questions: vec![question.clone()] };
    for (said, selected, own) in [("Blue", vec!["b".to_string()], None), ("Something green", vec![], Some("Something green".to_string()))] {
        let mark = there.list(None, 0).await.mark;
        let waits = there.list(Some(&mark), 20);
        let asks = async { there.st.questions.register("eva", &from.session, batch()) };
        let (list, (asked, heard)) = tokio::join!(waits, asks);
        assert_eq!(list.rows[0].state, State::NeedsYou, "a question is heard without a write into the database");
        let news = there.chat(&from.session, 0, 0).await;
        assert_eq!(news.waiting[0].options, ["Red", "Blue"]);
        assert_eq!(news.waiting[0].request, asked.id);
        there.reply(&from.session, &asked.id, said).await.unwrap();
        let answer = heard.await.unwrap().answers.remove(0);
        assert_eq!((answer.selected, answer.custom_text), (selected, own));
        assert_eq!(there.reply(&from.session, &asked.id, said).await, Err(No::Gone));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_that_the_owner_put_away_or_hides_is_not_there() {
    let there = there(vec![sse_text("Hello."); 3]);
    let chat = there.st.db.create_thread_in_project("eva", "Secret plans", Some(&there.project)).unwrap().id;
    let from = there.say_in(1, Some(&chat), "Say hello.").await.unwrap();
    there.answered(&from).await;
    assert_eq!(there.list(None, 0).await.rows.len(), 1);
    there.st.db.open_conn().unwrap().execute("UPDATE projects SET shown=0", []).unwrap();
    assert!(there.list(None, 0).await.rows.is_empty());
    let ask = Work::ChatRead { with_project: false, agent: "eva".into(), id: chat.clone(), after: 0, wait: 0, seen: None, before: None };
    assert_eq!(there.work(ask).await, Err(No::Gone));
    assert_eq!(there.say_in(2, Some(&chat), "Again.").await, Err(No::Gone));
    // The same chat of another agent.
    let ask = Work::ChatStop { agent: "other".into(), id: chat };
    assert_eq!(there.work(ask).await, Err(No::Gone));
}

/// The sign-in opens the chats of this Eva as well, and Windows has no other way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chats_also_come_with_the_sign_in_and_sessions_do_not() {
    let there = there(vec![]);
    let ask = |body: Value| received(there.st.clone(), body, false);
    let list = ask(json!({"do": "chats_list", "seen": null, "wait": 0})).await;
    assert_eq!((&list["ok"], &list["answer"]["rows"]), (&json!(true), &json!([])));
    assert_eq!(ask(json!({"do": "session_interrupt", "id": "ws_1"})).await, json!({"no": "only_by_command"}));
}

/// A reader who heard "it works" hears the end at once, also when nothing else is new by then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_end_of_an_answer_is_heard_and_the_answer_comes_once() {
    let there = there(vec![sse_text("Hello.")]);
    let from = there.say_in(1, None, "Say hello.").await.unwrap();
    let end = there.answered(&from).await;
    let read = |seen: Option<&str>, wait| Work::ChatRead {
        with_project: false,
        agent: "eva".into(), id: from.session.clone(), after: end.number, wait, seen: seen.map(Into::into), before: None,
    };
    let begun = std::time::Instant::now();
    let Ok(Done::News(news)) = there.work(read(Some("0123456789abcdef"), 25)).await else { panic!() };
    assert!(begun.elapsed().as_secs() < 5, "it does not wait for something newer");
    assert_eq!((news.state, news.events.len(), news.model.as_str()), (State::Idle, 0, "demo-model"));
    // With the mark of today it waits.
    let Ok(Done::News(same)) = there.work(read(Some(&news.mark), 1)).await else { panic!() };
    assert!(begun.elapsed().as_secs_f32() >= 1.0 && same.mark == news.mark);

    // The answer is saved, and the turn is not over yet.
    let turn = crate::activity::TurnRecorder::start(&there.st.db, "eva", &from.session, Box::new(|_| {}));
    let feed = crate::chat_live::Feed::new(tokio::sync::mpsc::unbounded_channel().0, "eva", &from.session);
    feed.start("turn", None);
    feed.send("delta", json!({"delta": "Hello."}));
    let Ok(Done::News(late)) = there.work(read(None, 0)).await else { panic!() };
    assert_eq!((late.state, late.now.as_str()), (State::Running, ""), "an answer that is saved is not shown as one that is written");
    assert_ne!(late.mark, news.mark);
    drop(turn);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_older_messages_of_a_long_chat_come_when_they_are_asked_for() {
    let there = there(vec![]);
    let chat = there.st.db.create_thread_in_project("eva", "Long", Some(&there.project)).unwrap().id;
    for n in 0..150 {
        there.st.db.append_message_in_thread("eva", &chat, if n % 2 == 0 { "user" } else { "assistant" }, "demo-model", &format!("Number {n}")).unwrap();
    }
    let first = there.chat(&chat, 0, 0).await;
    assert_eq!((first.events.len(), first.earlier, first.events[0].text.as_str()), (60, true, "Number 90"));
    let (mut all, mut before, mut earlier) = (first.events, 0, true);
    while earlier {
        before = all[0].number.min(before.max(all[0].number));
        let ask = Work::ChatRead { with_project: false, agent: "eva".into(), id: chat.clone(), after: 0, wait: 0, seen: None, before: Some(before) };
        let Ok(Done::News(news)) = there.work(ask).await else { panic!() };
        assert!(!news.events.is_empty());
        earlier = news.earlier;
        all.splice(0..0, news.events);
    }
    let texts: Vec<_> = all.iter().map(|e| e.text.clone()).collect();
    assert_eq!(texts, (0..150).map(|n| format!("Number {n}")).collect::<Vec<_>>());
}

/// The agent may change files here without asking, and the owner allowed this kind of step for the
/// chat. A message from another computer asks all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_never_asks_here_asks_for_a_message_from_another_computer() {
    let write = |name: &str| sse_tool_call(name, "write_file", &json!({"path": "notes.txt", "content": "Hello"}).to_string());
    let there = there(vec![write("one"), sse_text("Done.")]);
    crate::approvals_exec::init_schema(&there.st.db).unwrap();
    let mut dot = there.st.db.get_dot("eva").unwrap().unwrap();
    (dot.id, dot.name, dot.capability) = ("forge".into(), "Forge".into(), "worktree_write".into());
    there.st.db.upsert_dot(&dot).unwrap();
    let chat = there.st.db.create_thread_in_project("forge", "Notes", Some(&there.project)).unwrap().id;
    let folder = there.home.join("demo-repo");
    let args = json!({"path": "notes.txt", "content": "Hello"});
    let step = eva_approvals::judge_call("write_file", &args, &folder);
    let grant = eva_approvals::scoped_grant("write_file", &args, &step, &folder, &[]).unwrap();
    let key = crate::harness_chat::scoped_allow_key(eva_worklevel::WorkLevel::Safe, eva_approvals::Mode::Strict, &grant);
    there.st.db.add_chat_session_allow("forge", &chat, &key, &grant.label()).unwrap();
    let say = Work::ChatSay { plan: false, seen_after: None, seen_project: None, model: None, ticket: ticket(1), agent: "forge".into(), id: Some(chat.clone()), text: "Write the notes.".into(), project: None };
    let Ok(Done::Started(_)) = there.work(say).await else { panic!() };
    for _ in 0..40 {
        let ask = Work::ChatRead { with_project: false, agent: "forge".into(), id: chat.clone(), after: 0, wait: 1, seen: None, before: None };
        let Ok(Done::News(news)) = there.work(ask).await else { panic!() };
        assert!(!news.events.iter().any(|e| e.kind == EventKind::Answer), "it was done without a question: {news:?}");
        if let Some(step) = news.waiting.first() {
            assert!(step.approval && step.text.contains("notes.txt"), "{step:?}");
            crate::activity::cancel_thread("forge", &chat);
            return;
        }
    }
    panic!("nobody was asked");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_that_nobody_can_answer_says_why_and_leaves_no_empty_chat() {
    let mut there = there(vec![]);
    let rows = |there: &There| there.st.db.list_threads("eva", 50).unwrap().len();
    let before = rows(&there);
    // The owner chose a program for this chat that is not there any more.
    let chat = there.st.db.create_thread_in_project("eva", "Old", None).unwrap().id;
    there.st.db.append_message_in_thread("eva", &chat, "user", "", "Hello").unwrap();
    assert_eq!(there.say_in(1, Some(&chat), "And now?").await, Err(No::OldChat));
    there.st.cfg = std::sync::Arc::new(toml::from_str("chat_engine = \"pi\"\n").unwrap());
    assert_eq!(there.say_in(2, None, "Say hello.").await, Err(No::NoAnswerer));
    assert_eq!(rows(&there), before + 1, "only the chat that was there");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_chat_without_a_chosen_project_does_not_silently_use_the_agents_default_project() {
    let there = there(vec![sse_text("I can only read here.")]);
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

    let started = there.say_in(1, None, "Write notes.txt").await.unwrap();
    let thread = there.st.db.get_thread(&started.session).unwrap().unwrap();
    assert_eq!(thread.project_id, None, "an older asker without a project choice must not silently work in the default project");

    there.answered(&started).await;
    let prompt = there.asked.lock().unwrap()[0].to_string();
    assert!(!prompt.contains("Build or Autonomous"), "prompt mentions modes that do not exist: {prompt}");
    assert!(prompt.contains("choose a project in this conversation"), "{prompt}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replaced_answer_reloads_the_paired_conversation() {
    let there = there(vec![sse_text("Blue.")]);
    let first = there.say_in(1, None, "Pick a colour.").await.unwrap();
    let old = there.answered(&first).await;
    let id = &first.session;
    let db = &there.st.db;
    db.open_conn().unwrap().execute("DELETE FROM messages WHERE thread_id=?1 AND sender='assistant'", [id]).unwrap();
    db.append_message_in_thread("eva", id, "assistant", "", "Green.").unwrap();
    let reset = there.chat(id, old.number, 0).await;
    assert_eq!(reset.number, 0);
    assert!(reset.events.is_empty());
    let latest = there.chat(id, 0, 0).await;
    assert!(latest.number > old.number);
    assert!(latest.events.iter().any(|e| e.text == "Green."));
    assert!(!latest.events.iter().any(|e| e.text == "Blue."));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_attach_keeps_the_same_history_and_asks_before_the_first_edit() {
    let write = sse_tool_call("one", "write_file", &json!({"path":"note.txt", "content":"Blue"}).to_string());
    let there = there(vec![sse_text("Blue."), write, sse_text("Done.")]);
    crate::approvals_exec::init_schema(&there.st.db).unwrap();
    let start = there.say_in(1, None, "Pick a colour.").await.unwrap();
    let old = there.answered(&start).await;
    assert!(json!(old).get("project").is_none());
    let id = &start.session;
    let read = |seen: Option<String>| Work::ChatRead {
        agent: "eva".into(), id: id.clone(), after: old.number, wait: 0, seen, before: None, with_project: true,
    };
    let Done::News(before) = there.work(read(None)).await.unwrap() else { panic!() };
    assert_eq!(before.project.as_deref(), Some(""));
    assert!(before.plan && !before.changes);
    let attach = Work::ChatAttach { agent: "eva".into(), id: id.clone(), project: there.project.clone(), after: old.number };
    let result = received(there.st.clone(), json!(attach), false).await;
    assert_eq!(result, json!({"ok":true, "answer":{}}));
    let Done::News(now) = there.work(read(Some(before.mark.clone()))).await.unwrap() else { panic!() };
    assert_eq!(now.project.as_ref(), Some(&there.project));
    assert!(now.plan && now.changes);
    assert_ne!(before.mark, now.mark);
    assert_eq!(old.number, now.number);
    assert!(now.events.is_empty());
    assert_eq!(there.work(attach).await, Err(No::Busy));
    let say = |n, seen_project, seen_after| Work::ChatSay {
        plan: false, seen_after: Some(seen_after),
        agent: "eva".into(), ticket: ticket(n), id: Some(id.clone()), text: "Write it down.".into(), project: None, seen_project, model: None,
    };
    assert_eq!(there.work(say(2, before.project, before.number)).await, Err(No::Busy));
    assert_eq!(there.work(say(3, now.project.clone(), now.number - 1)).await, Err(No::Busy));
    let Done::Started(next) = there.work(say(4, now.project, now.number)).await.unwrap() else { panic!() };
    assert_eq!(next.session, *id);
    let pending = there.answered(&next).await;
    assert_eq!(pending.state, State::NeedsYou, "{pending:?}");
    let step = &pending.waiting[0];
    assert!(step.approval && step.folder.contains("demo-repo"));
    let file = there.home.join("demo-repo/note.txt");
    assert!(!file.exists());
    there.reply(id, &step.request, "allow").await.unwrap();
    assert_eq!(there.answered(&next).await.state, State::Idle);
    assert_eq!(std::fs::read_to_string(file).unwrap(), "Blue");
    assert_eq!(there.list(None, 0).await.rows.len(), 1);
    let history = there.chat(id, 0, 0).await;
    assert!(history.events.starts_with(&old.events));
    let prompt = there.asked.lock().unwrap()[1].to_string();
    assert!(prompt.contains("Pick a colour.") && prompt.contains("Blue."), "{prompt}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_attach_plan_turn_reads_the_project_without_write_tools_or_an_approval() {
    let there = there(vec![
        sse_tool_call("inspect", "read_file", r#"{"path":"note.txt"}"#),
        sse_tool_call("change", "write_file", r#"{"path":"change.txt","content":"No"}"#),
        sse_text("The notes say blue."),
    ]);
    crate::approvals_exec::init_schema(&there.st.db).unwrap();
    let folder = there.home.join("demo-repo");
    std::fs::write(folder.join("note.txt"), "A blue folder").unwrap();
    let ask = Work::ChatSay {
        plan: true, agent: "eva".into(), ticket: ticket(1), id: None, project: Some(there.project.clone()),
        seen_after: None, seen_project: None, model: None, text: "Read note.txt and plan a change.".into(),
    };
    let Done::Started(started) = there.work(ask).await.unwrap() else { panic!() };
    let end = there.answered(&started).await;
    assert_eq!(end.state, State::Idle, "{end:?}");
    let calls = there.asked.lock().unwrap();
    let tools: Vec<_> = calls[0]["tools"].as_array().unwrap().iter().filter_map(|t| t["function"]["name"].as_str()).collect();
    assert!(tools.contains(&"read_file") && calls[1].to_string().contains("A blue folder"), "{tools:?}");
    for denied in ["write_file", "edit_file", "run_command", "open_folder", "start_workbench_run"] {
        assert!(!tools.contains(&denied), "{tools:?}");
    }
    assert!(!folder.join("change.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_attach_rejects_stale_active_hidden_and_competing_requests() {
    let there = there(vec![sse_text("Blue.")]);
    let start = there.say_in(1, None, "Pick a colour.").await.unwrap();
    let id = &start.session;
    let last = there.answered(&start).await.number;
    let ask = |agent: &str, after| Work::ChatAttach {
        agent: agent.into(), id: id.clone(), project: there.project.clone(), after,
    };
    let attach = ask("eva", last);
    assert_eq!(there.work_as("local-agent", attach.clone()).await, Err(No::Failed));
    assert_eq!(there.work(ask("other", last)).await, Err(No::Gone));
    assert_eq!(there.work(ask("eva", last - 1)).await, Err(No::Busy));
    let db = &there.st.db;
    let conn = db.open_conn().unwrap();
    conn.execute("UPDATE projects SET shown=0", []).unwrap();
    assert_eq!(there.work(attach.clone()).await, Err(No::Gone));
    conn.execute("UPDATE projects SET shown=1", []).unwrap();
    conn.execute("UPDATE messages SET turn_outcome='running' WHERE sender='user'", []).unwrap();
    assert_eq!(there.work(attach.clone()).await, Err(No::Busy));
    conn.execute("UPDATE messages SET turn_outcome='done' WHERE sender='user'", []).unwrap();
    db.archive_thread("eva", id, true).unwrap();
    assert_eq!(there.work(attach.clone()).await, Err(No::Gone));
    db.archive_thread("eva", id, false).unwrap();
    assert_eq!(db.get_thread(id).unwrap().unwrap().project_id, None);
    let (a, b) = tokio::join!(there.work(attach.clone()), there.work(attach));
    assert!(matches!((a, b), (Ok(_), Err(No::Busy)) | (Err(No::Busy), Ok(_))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_chat_with_a_chosen_project_changes_files_after_yes_and_not_after_no() {
    let write = |name: &str, path: &str, content: &str| {
        sse_tool_call(name, "write_file", &json!({"path": path, "content": content}).to_string())
    };
    let there = there(vec![
        write("one", "notes.txt", "From afar"),
        write("two", "denied.txt", "Nope"),
        sse_text("Done."),
    ]);
    crate::approvals_exec::init_schema(&there.st.db).unwrap();

    let from = there.say_at(1, "eva", None, Some(&there.project), "Write both files.").await.unwrap();
    let thread = there.st.db.get_thread(&from.session).unwrap().unwrap();
    assert_eq!(thread.project_id.as_deref(), Some(there.project.as_str()));

    // First write asks with the project folder; allow writes the file.
    let first = there.answered(&from).await;
    assert_eq!(first.state, State::NeedsYou, "{first:?}");
    let step = &first.waiting[0];
    assert!(step.approval && step.folder.contains("demo-repo") && step.text.contains("From afar"), "{step:?}");
    there.reply(&from.session, &step.request, "allow").await.unwrap();

    // Second write asks; deny leaves no file.
    let mut second = there.chat(&from.session, first.number, 5).await;
    for _ in 0..20 {
        if !second.waiting.is_empty() {
            break;
        }
        second = there.chat(&from.session, first.number, 5).await;
    }
    assert_eq!(std::fs::read_to_string(there.home.join("demo-repo/notes.txt")).unwrap(), "From afar");
    let step2 = &second.waiting[0];
    assert!(step2.approval && step2.folder.contains("demo-repo") && step2.text.contains("Nope"), "{step2:?}");
    there.reply(&from.session, &step2.request, "deny").await.unwrap();

    let end = there.answered(&from).await;
    assert_eq!(end.state, State::Idle, "{end:?}");
    assert!(!there.home.join("demo-repo/denied.txt").exists(), "denied file must not be written");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_places_lists_visible_projects_usual_and_why_changes_are_refused() {
    let there = there(vec![sse_text("Hello.")]);
    // Add a sandboxed project and a hidden project.
    let sandbox_dir = there.home.join("boxed");
    let hidden_dir = there.home.join("secret");
    std::fs::create_dir_all(&sandbox_dir).unwrap();
    std::fs::create_dir_all(&hidden_dir).unwrap();
    let (crate::projects::AddOutcome::Added(sandbox) | crate::projects::AddOutcome::AlreadyAdded(sandbox)) =
        crate::projects::add_project(&there.st.db, &sandbox_dir, None).unwrap();
    let (crate::projects::AddOutcome::Added(hidden) | crate::projects::AddOutcome::AlreadyAdded(hidden)) =
        crate::projects::add_project(&there.st.db, &hidden_dir, None).unwrap();
    there.st.db.open_conn().unwrap().execute("UPDATE projects SET sandbox_enabled=1 WHERE id=?1", [&sandbox.id]).unwrap();
    there.st.db.open_conn().unwrap().execute("UPDATE projects SET shown=0 WHERE id=?1", [&hidden.id]).unwrap();

    // Set eva's usual project to demo-repo.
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

    // Works through sign-in route (by_command = false, e.g. Windows).
    let raw = received(there.st.clone(), json!({"do": "chat_places", "agent": "eva"}), false).await;
    assert_eq!(raw["ok"], true, "{raw}");
    let got = there.places_of("eva").await.unwrap();
    assert_eq!(got.usual, there.project);
    assert!(!got.places.iter().any(|p| p.id == hidden.id), "hidden project is not offered");
    let main = got.places.iter().find(|p| p.id == there.project).unwrap();
    assert_eq!((main.name.as_str(), main.folder.as_str(), main.changes, main.why), ("demo-repo", "~/demo-repo", true, None));
    let boxed = got.places.iter().find(|p| p.id == sandbox.id).unwrap();
    assert_eq!((boxed.changes, boxed.why), (false, Some(ChatWhy::Sandbox)));

    // Hidden and missing projects are refused on chat_say; explicit "" starts with no project.
    assert_eq!(there.say_at(1, "eva", None, Some(&hidden.id), "Hi").await, Err(No::Gone));
    assert_eq!(there.say_at(2, "eva", None, Some("p_missing"), "Hi").await, Err(No::Gone));
    let none = there.say_at(3, "eva", None, Some(""), "Hi").await.unwrap();
    assert_eq!(there.st.db.get_thread(&none.session).unwrap().unwrap().project_id, None);

    // If usual project becomes hidden, usual falls back to empty.
    there.st.db.open_conn().unwrap().execute("UPDATE projects SET shown=0 WHERE id=?1", [&there.project]).unwrap();
    assert_eq!(there.places_of("eva").await.unwrap().usual, "");
    there.st.db.open_conn().unwrap().execute("UPDATE projects SET shown=1 WHERE id=?1", [&there.project]).unwrap();

    // Codex / Claude Code / Antigravity report only_looks; read-only agent reports read_only.
    let mut dot = there.st.db.get_dot("eva").unwrap().unwrap();
    (dot.id, dot.name, dot.capability) = ("agent-codex".into(), "Codex".into(), "orchestrator".into());
    there.st.db.upsert_dot(&dot).unwrap();
    let mut codex_opts = crate::agent_spaces::Options::default();
    codex_opts.model.engine = "codex".into();
    there
        .st
        .db
        .open_conn()
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('agent-codex',1,'',1,0,?1)",
            [serde_json::to_string(&codex_opts).unwrap()],
        )
        .unwrap();
    let codex = there.places_of("agent-codex").await.unwrap();
    assert!(codex.places.iter().all(|p| !p.changes && p.why == Some(ChatWhy::OnlyLooks)), "{codex:?}");

    (dot.id, dot.name, dot.capability) = ("agent-reader".into(), "Reader".into(), "read_only".into());
    there.st.db.upsert_dot(&dot).unwrap();
    let reader = there.places_of("agent-reader").await.unwrap();
    let reader_main = reader.places.iter().find(|p| p.id == there.project).unwrap();
    assert_eq!((reader_main.changes, reader_main.why), (false, Some(ChatWhy::ReadOnly)));
}

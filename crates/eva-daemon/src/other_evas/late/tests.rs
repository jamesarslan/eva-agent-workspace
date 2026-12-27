use super::*;
use crate::harness_chat::tests::{sse_text, sse_tool_call};
use crate::other_evas::test_kit::*;
use crate::other_evas::work_tests::kit::*;
use eva_machines::other_eva::{SessionLine, SessionState};

/// Let the time of every row come now, and let it be sent `ago` seconds before.
fn later(chat: &Chat, ago: i64) {
    let sql = "UPDATE sent_work SET next_at=0, sent_at=?1";
    chat.st.db.open_conn().unwrap().execute(sql, [now() - ago]).unwrap();
}

async fn look_again(chat: &Chat) {
    later(chat, 60);
    look_at_all(&chat.st.db).await;
}

/// The next look at everything that somebody waits for, without the time before it.
pub(in crate::other_evas) async fn look_now(db: &EvaDb) {
    db.open_conn().unwrap().execute("UPDATE sent_work SET next_at=0", []).unwrap();
    look_at_all(db).await;
}

async fn until_told(chat: &Chat) -> Vec<(String, String)> {
    for _ in 0..200 {
        look_again(chat).await;
        let told = chat.told();
        if !told.is_empty() {
            return told;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no result came")
}

/// What the page Computers shows without asking that computer itself.
async fn on_the_page(chat: &Chat, shows: impl Fn(&[SessionLine]) -> bool) {
    for _ in 0..200 {
        if Computers::of(&chat.st.db).seen(BOX).overview.is_some_and(|there| shows(&there.sessions)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the page still shows an old answer")
}

fn start(message: &str) -> Value {
    json!({"computer": "gpu-box", "do": "start", "message": message})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_comes_into_the_chat_once_also_after_a_restart() {
    let step = sse_tool_call("c1", "run_command", r#"{"program":"ls"}"#);
    let there = there(vec![step, sse_text("There are **two** files."), sse_text("Both are short.")]);
    let chat = chat(there.way());
    chat.work(start("List the files.")).await;
    assert_eq!(next_look(&chat.st.db).map(|wait| (15..=20).contains(&wait.as_secs())), Some(true));
    look_at_all(&chat.st.db).await;
    assert!(chat.told().is_empty(), "it is not time yet");

    let told = until_told(&chat).await;
    let expected = (RESULT_CAME.to_string(), "Result of the session on gpu-box in demo-repo:\n\nThere are **two** files.".to_string());
    assert_eq!(told, [expected]);
    assert_eq!(next_look(&chat.st.db), None, "nobody asks that computer any more");

    // Another Eva on the same data, as after a restart, knows that it said so.
    let mut again = chat.st.clone();
    again.db = EvaDb::open(chat.st.db.data_dir().join("eva.db")).unwrap();
    look_at_all(&again.db).await;
    look_again(&chat).await;
    assert_eq!(chat.told().len(), 1);

    // One more message, one more result.
    chat.work(json!({"computer": "gpu-box", "do": "say", "message": "How long are they?"})).await;
    for _ in 0..200 {
        look_again(&chat).await;
        if chat.told().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(chat.told()[1].1, "Result of the session on gpu-box in demo-repo:\n\nBoth are short.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_comes_later_that_the_agent_read_itself_or_that_was_stopped() {
    let there = there(vec![sse_text("Hello."), sse_text("Hello again.")]);
    let chat = chat(there.way());
    chat.work(start("Say hello.")).await;
    assert!(chat.look(json!({"computer": "gpu-box", "what": "read"})).await.contains("Agent: Hello."));
    look_again(&chat).await;
    chat.work(json!({"computer": "gpu-box", "do": "say", "message": "Again."})).await;
    chat.work(json!({"computer": "gpu-box", "do": "stop"})).await;
    look_again(&chat).await;
    assert!(chat.told().is_empty() && next_look(&chat.st.db).is_none());

    // A Work session reads its results itself.
    let origin = tools::Origin::Work { session: "ws_own".into() };
    let ran = chat.call_from(origin, tools::WORK, start("Say hello.")).await;
    assert!(ran.content.contains("when you need it"), "{}", ran.content);
    assert_eq!(next_look(&chat.st.db), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_waits_for_the_person_says_so_once_and_its_result_still_comes() {
    let there = there(vec![sse_tool_call("c1", "run_command", r#"{"program":"mkdir","args":["../made"]}"#), sse_text("I left it.")]);
    let chat = chat(there.way());
    let said = chat.work(start("Make a folder next to this one.")).await;
    let told = until_told(&chat).await;
    assert_eq!(told[0].0, WAITS);
    assert!(told[0].1.starts_with("The session on gpu-box in demo-repo waits for you. Answer it on its page under Computers.\n\nmkdir ../made"), "{told:?}");
    look_again(&chat).await;
    assert_eq!(chat.told().len(), 1);
    // The page Computers does not keep its answer from before.
    on_the_page(&chat, |sessions| sessions.iter().any(|s| s.state == SessionState::NeedsYou)).await;

    let id = said[said.find("ws_").unwrap()..].chars().take(13).collect::<String>();
    let request = there.read(&id, 0, 0).await.waiting[0].request.clone();
    there.work(Work::SessionAnswer { id, request, answer: "deny".into() }).await.unwrap();
    for _ in 0..200 {
        look_again(&chat).await;
        if chat.told().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(chat.told()[1].1.ends_with("I left it."), "{:?}", chat.told());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_agent_here_read_itself_is_not_said_again() {
    let there = there(vec![sse_tool_call("c1", "run_command", r#"{"program":"mkdir","args":["../made"]}"#)]);
    let chat = chat(there.way());
    let said = chat.work(start("Make a folder next to this one.")).await;
    let read = chat.look(json!({"computer": "gpu-box", "what": "read"})).await;
    assert!(read.contains("Only the person can give it"), "{read}");
    look_again(&chat).await;
    assert!(chat.told().is_empty(), "{:?}", chat.told());
    assert!(next_look(&chat.st.db).is_some(), "its result still comes");
    let id: String = said[said.find("ws_").unwrap()..].chars().take(13).collect();
    there.sessions().end_session("owner", &id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_looks_for_longer_than_a_day_or_at_a_computer_that_was_removed() {
    let there = there(vec![sse_text("Hello.")]);
    let way = there.way();
    let chat = chat(way.clone());
    chat.work(start("Say hello.")).await;
    later(&chat, GIVE_UP + 1);
    look_at_all(&chat.st.db).await;
    assert!(way.sent("session_read").is_empty() && next_look(&chat.st.db).is_none());

    chat.work(start("Say hello.")).await;
    machines(&chat.st.db.data_dir()).remove(BOX).unwrap();
    look_again(&chat).await;
    assert!(way.sent("session_read").is_empty() && next_look(&chat.st.db).is_none() && chat.told().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_computer_that_does_not_answer_is_asked_less_and_less() {
    let there = there(vec![sse_text("Hello.")]);
    let way = there.way();
    let chat = chat(way.clone());
    chat.work(start("Say hello.")).await;
    way.breaks.lock().unwrap().insert("session_read", 9);
    later(&chat, 60);
    look_at_all(&chat.st.db).await;
    assert!(next_look(&chat.st.db).is_some_and(|wait| wait.as_secs() <= 20));
    later(&chat, SLOW_AFTER + 1);
    look_at_all(&chat.st.db).await;
    assert!(next_look(&chat.st.db).is_some_and(|wait| wait.as_secs() > 100));
    assert!(chat.told().is_empty());
    way.breaks.lock().unwrap().clear();
    assert_eq!(until_told(&chat).await.len(), 1);
}

#[test]
fn a_result_is_what_the_agent_said_after_its_last_step() {
    let event = |kind, text: &str| Event { number: 1, kind, text: text.into() };
    let step = event(EventKind::Step, "ls");
    let (first, last) = (event(EventKind::Answer, "I look first."), event(EventKind::Answer, "Done."));
    assert_eq!(result(&[first.clone(), step.clone(), last]), "Done.");
    assert_eq!(result(&[first, step]), "I look first.");
    assert_eq!(result(&[event(EventKind::Person, "Hello")]), "");
}

#[test]
fn a_session_that_was_cut_off_is_no_result() {
    let event = |kind, text: &str| Event { number: 1, kind, text: text.into() };
    let (first, step) = (event(EventKind::Answer, "I start now."), event(EventKind::Step, "sleep 45"));
    let why = event(EventKind::Note, "Eva restarted while this session was open.");
    assert_eq!(cut_off(&[first.clone(), step.clone(), why.clone()]), Some("Eva restarted while this session was open."));
    let done = event(EventKind::Answer, "Done.");
    assert_eq!(cut_off(&[first, step.clone(), done, why]), None, "it was done before Eva restarted");
    assert_eq!(cut_off(&[step]), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_stops_because_eva_restarted_there_says_so() {
    let mut there = there(vec![sse_tool_call("c1", "run_command", r#"{"program":"mkdir","args":["../made"]}"#)]);
    let chat = chat(there.way());
    let said = chat.work(start("Make a folder next to this one.")).await;
    until_told(&chat).await;

    // The same data with nothing in memory, as after a restart.
    let before = Arc::clone(there.sessions());
    crate::work_sessions::recover_interrupted(&there.st.db).unwrap();
    there.st.work_sessions = Some(Arc::new(crate::work_sessions::WorkSessionManager::new(Arc::clone(&there.st.cfg), there.st.db.clone())));
    connect(&chat.st, there.way());
    look_again(&chat).await;
    let told = chat.told();
    let id: String = said[said.find("ws_").unwrap()..].chars().take(13).collect();
    before.end_session("owner", &id).await.unwrap();
    assert_eq!(told.len(), 2, "{told:?}");
    let says = "The session on gpu-box in demo-repo stopped before it had a result.\n\nEva restarted while this session was open.";
    assert_eq!(told[1].1, says);
    assert_eq!(next_look(&chat.st.db), None);
}

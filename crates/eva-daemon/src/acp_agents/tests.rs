use super::chat::{turn, Kept, Message};
use super::stand_in::{self, environment, heard_of};
use super::*;
use serde_json::{json, Value};
use crate::agent_cli_chat::CliInvocationOutcome;
use crate::agent_profiles::host::SignIn;
use crate::agent_spaces::access::Access;
use crate::approvals_exec::Decider;
use crate::config::EvaConfig;
use crate::db::EvaDb;
use crate::questions_api::QuestionBroker;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Here {
    _temp: tempfile::TempDir,
    db: EvaDb,
    cfg: EvaConfig,
    agent: PathBuf,
    folder: PathBuf,
    cancel: AtomicBool,
    cards: RefCell<Vec<Value>>,
    text: RefCell<String>,
    questions: Arc<QuestionBroker>,
}

/// What the test does when a card comes.
enum Does { Yes, No, Stop, Nothing }

impl Here {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let mut db = EvaDb::open(temp.path().join("data").join("eva.db")).unwrap();
        crate::approvals_exec::init_schema(&db).unwrap();
        eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        db.direct_chat = true;
        db.project_access = Access::Ask;
        let (agent, folder) = (temp.path().join("agent"), temp.path().join("demo-repo"));
        std::fs::create_dir_all(&folder).unwrap();
        Self { db, cfg: EvaConfig::default(), agent, folder, cancel: AtomicBool::new(false), cards: RefCell::default(), text: RefCell::default(), questions: Arc::new(QuestionBroker::new()), _temp: temp }
    }

    fn say(&self, program: Program, how: &str, prompt: &str, does: Does) -> Result<CliInvocationOutcome, String> {
        self.say_with(program, how, prompt, does, |_| {})
    }

    fn say_with(&self, program: Program, how: &str, prompt: &str, does: Does, change: impl for<'a> FnOnce(&mut Message<'a>)) -> Result<CliInvocationOutcome, String> {
        let bin = stand_in::program(&self.agent, how);
        let progress = |stage: &str, _: &str, id: Option<&str>| {
            let Some(id) = id.filter(|_| stage == "approval") else { return };
            let card = self.db.get_approval(id).unwrap().unwrap();
            self.cards.borrow_mut().push(serde_json::from_str(&card.action_payload_json).unwrap());
            let yes = match does {
                Does::Yes => true,
                Does::No => false,
                Does::Stop => return self.cancel.store(true, Ordering::Relaxed),
                Does::Nothing => return,
            };
            let who = Decider { actor: "local-owner".into(), via: "test".into() };
            crate::approvals_exec::decide(&self.cfg, &self.db, id, yes, None, &who, None).unwrap();
        };
        let on_delta = |text: &str| self.text.borrow_mut().push_str(text);
        let mut message = Message {
            cfg: &self.cfg, db: &self.db, actor: "local-owner", dot: "eva", thread: "main", turn: "t-1", program, bin: &bin, folder: &self.folder, project: None,
            only_looks: false, model: None, goes_on: None, prompt, questions: Some(&self.questions), progress: &progress, on_delta: &on_delta, cancel: &self.cancel,
        };
        change(&mut message);
        turn(message)
    }

    fn modes(&self) -> Vec<Value> { heard_of(&self.agent, "session/set_config_option").into_iter().map(|frame| frame["params"]["value"].clone()).collect() }

    fn answers(&self) -> Vec<Value> { stand_in::heard(&self.agent).into_iter().filter(|frame| frame.get("method").is_none()).collect() }
}

#[test]
fn the_page_about_them_says_what_eva_says() {
    let page = include_str!("../../../../docs/more-coding-agents.md").replace("\\|", "|");
    for program in Program::ALL {
        let install = program.install();
        for words in [program.label(), install.page, install.unix, install.windows, program.accounts()].into_iter().chain(program.login().split(", then ")).chain(program.logout().split(", then ")) {
            assert!(page.contains(words), "{}: {words}", program.id());
        }
    }
}

#[test]
fn an_answer_comes_whole_with_its_price_and_the_agent_ends_with_all_it_started() {
    let here = Here::new();
    let said = here.say(Program::Qwen, "works", "hello", Does::Nothing).unwrap();
    assert_eq!((said.answer.as_str(), here.text.borrow().as_str()), ("Grüezi mitenand", "Grüezi mitenand"));
    assert_eq!((said.model_used.as_str(), said.session.as_str(), said.cancelled), ("qwen/small", "talk-1", false));
    assert!(said.notices.iter().any(|notice| notice.text == "Qwen Code says this conversation has cost 0.2500 USD so far."), "{:?}", said.notices);
    // It starts in a way that does not ask, so that is changed before the message.
    assert_eq!(here.modes(), ["default"]);
    assert_eq!(heard_of(&here.agent, "session/close").len(), 1);
    assert!(!stand_in::runs(&here.agent), "a helper was left behind");
    assert_eq!(environment(&here.agent)["EVA_API_BEARER_TOKEN"], Value::Null);
}

#[test]
fn a_step_waits_for_the_person_and_their_answer_counts_once() {
    let here = Here::new();
    let said = here.say(Program::Qwen, "works", "run it", Does::Yes).unwrap();
    assert!(here.folder.join("made").is_dir());
    assert_eq!((said.tools_used.len(), said.tools_used[0].name.as_str(), said.tools_used[0].failed, said.tools_used[0].allowed), (1, "bash", false, true));
    let card = here.cards.borrow()[0].clone();
    assert_eq!((card["tool"].as_str(), card["command"].as_str()), (Some("bash"), Some("mkdir made")), "{card}");
    assert_eq!(here.answers()[0]["result"]["outcome"]["optionId"], "yes", "never the lasting yes");

    let here = Here::new();
    let said = here.say(Program::Qwen, "works", "run it", Does::No).unwrap();
    assert!(!here.folder.join("made").exists() && said.tools_used[0].failed);
    assert_eq!(here.answers()[0]["result"]["outcome"]["optionId"], "no");
}

#[test]
fn a_hosted_judge_hears_nothing_of_this_chat_without_a_yes() {
    let here = Here::new();
    let hosted: EvaConfig = toml::from_str("[[lanes]]\nid = \"far\"\nkind = \"openai\"\nbase_url = \"https://api.openai.com/v1\"\nmodel = \"demo-model\"\n").unwrap();
    crate::second_look::answers(&here.cfg, &here.db, "eva/moved", hosted.lanes[0].to_lane().as_ref());
    assert!(!crate::second_look::working_in("eva/moved").private);
    here.say_with(Program::Kimi, "works", "hello", Does::Nothing, |message| message.thread = "moved").unwrap();
    assert!(crate::second_look::working_in("eva/moved").private);
}

#[test]
fn two_open_steps_are_asked_one_after_the_other() {
    let here = Here::new();
    here.say(Program::Kimi, "works", "run two", Does::Yes).unwrap();
    assert!(here.folder.join("made").is_dir() && here.folder.join("more").is_dir());
    assert_eq!(here.cards.borrow().len(), 2);
}

#[test]
fn stop_while_a_card_stands_answers_the_agent_and_closes_the_card() {
    let here = Here::new();
    let said = here.say(Program::Kimi, "works", "run it", Does::Stop).unwrap();
    assert!(said.cancelled && !here.folder.join("made").exists());
    assert_eq!(here.answers()[0]["result"]["outcome"]["outcome"], "cancelled");
    assert_eq!(heard_of(&here.agent, "session/cancel").len(), 1);
    assert!(!stand_in::runs(&here.agent));
    let until = Instant::now() + Duration::from_secs(5);
    while here.db.list_approvals(5).unwrap().iter().any(|card| card.status == "pending") {
        assert!(Instant::now() < until, "the card stays");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_step_that_the_agent_takes_back_leaves_no_card() {
    let here = Here::new();
    let said = here.say(Program::Kimi, "works", "take it back", Does::Nothing).unwrap();
    assert!(!said.cancelled && here.answers().is_empty());
    let until = Instant::now() + Duration::from_secs(5);
    while here.db.list_approvals(5).unwrap().iter().any(|card| card.status == "pending") {
        assert!(Instant::now() < until, "the card stays");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_question_with_fields_goes_to_the_person() {
    let here = Here::new();
    let broker = Arc::clone(&here.questions);
    let person = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(batch) = broker.list_pending(Some("eva"), Some("main")).into_iter().next() {
                broker.answer(&batch.id, false, serde_json::from_value(json!([{"question_id": "colour", "selected": ["blue"]}])).unwrap()).unwrap();
                return batch;
            }
            assert!(Instant::now() < until, "no question came");
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let said = here.say(Program::Kimi, "works", "ask me", Does::Nothing).unwrap();
    let batch = person.join().unwrap();
    assert_eq!((batch.title.as_deref(), batch.intro.as_deref()), (Some("Kimi Code asks"), Some("Which one?")));
    assert_eq!(said.answer, r#"{"action":"accept","content":{"colour":"blue"}}"#);
}

#[test]
fn an_agent_that_may_only_look_works_in_its_plan_and_gets_no_yes() {
    let here = Here::new();
    here.say_with(Program::Kimi, "works", "run it", Does::Yes, |message| message.only_looks = true).unwrap();
    assert_eq!(here.modes(), ["plan"]);
    assert!(here.cards.borrow().is_empty() && !here.folder.join("made").exists());
    let why = here.say_with(Program::Goose, "works", "hello", Does::Yes, |message| message.only_looks = true).err().unwrap();
    assert!(why.starts_with("Goose has no way of working that only reads"), "{why}");
}

#[test]
fn the_chosen_model_answers_or_nothing_is_sent() {
    let here = Here::new();
    let said = here.say_with(Program::Qwen, "works", "hello", Does::Nothing, |message| message.model = Some("maker/big")).unwrap();
    assert_eq!(said.model_used, "qwen/maker/big");
    let here = Here::new();
    let why = here.say_with(Program::Qwen, "works", "hello", Does::Nothing, |message| message.model = Some("gone")).err().unwrap();
    assert_eq!(why, "Qwen Code does not offer the model gone now. Choose another one. Nothing was sent.");
    assert!(heard_of(&here.agent, "session/prompt").is_empty());
}

#[test]
fn a_missing_sign_in_is_said_with_the_own_command_of_the_agent() {
    let here = Here::new();
    let why = here.say(Program::Copilot, "signed-out", "hello", Does::Nothing).err().unwrap();
    assert_eq!(why, "GitHub Copilot is not signed in on this computer. Sign in with its own command: copilot login");
    assert_eq!(crate::agent_profiles::host::signed_out(&why), Some(("copilot", false)));
    assert!(heard_of(&here.agent, "authenticate").is_empty(), "Eva never signs in");
    let looked = look(Program::Copilot, &stand_in::program(&here.agent, "signed-out"));
    assert_eq!((looked.sign_in, looked.version.as_str()), (SignIn::No, "1.2.3"));
    let looked = look(Program::Copilot, &stand_in::program(&here.agent, "works"));
    assert_eq!((looked.sign_in, looked.models.len()), (SignIn::Yes, 2));
    assert!(!stand_in::runs(&here.agent));
}

#[test]
fn a_chat_goes_on_in_the_conversation_of_the_agent() {
    let here = Here::new();
    let said = here.say_with(Program::Kimi, "works", "with the last messages: hello", Does::Nothing, |message| message.goes_on = Some(("talk-1", "only hello"))).unwrap();
    assert_eq!(said.answer, "Grüezi mitenand", "the old answers are not shown again");
    assert_eq!(heard_of(&here.agent, "session/load")[0]["params"]["sessionId"], "talk-1");
    assert_eq!(heard_of(&here.agent, "session/prompt")[0]["params"]["prompt"][0]["text"], "only hello");
    // One that is gone starts again, and then the last messages go along.
    let here = Here::new();
    here.say_with(Program::Kimi, "forgets", "with the last messages: hello", Does::Nothing, |message| message.goes_on = Some(("talk-1", "only hello"))).unwrap();
    assert_eq!(heard_of(&here.agent, "session/prompt")[0]["params"]["prompt"][0]["text"], "with the last messages: hello");
}

#[test]
fn the_kept_conversation_counts_only_while_the_chat_is_as_it_was() {
    let here = Here::new();
    let data = here.db.data_dir();
    here.db.append_message_in_thread("eva", "main", "user", "", "hello").unwrap();
    let answer = here.db.append_message_in_thread("eva", "main", "assistant", "kimi", "hi").unwrap();
    let find = |folder: &Path| Kept::find(&data, Program::Kimi, "eva", "main", folder, &here.db.prompt_history("eva", "main", 4).unwrap());
    assert_eq!(find(&here.folder), None);
    Kept::save(&data, Program::Kimi, "eva", "main", &here.folder, "talk-1", answer.id);
    assert_eq!(find(&here.folder).as_deref(), Some("talk-1"));
    assert_eq!(find(&data), None, "another folder");
    assert_eq!(Kept::find(&data, Program::Qwen, "eva", "main", &here.folder, &here.db.prompt_history("eva", "main", 4).unwrap()), None);
    // Another agent answered in between.
    here.db.append_message_in_thread("eva", "main", "assistant", "codex", "hi too").unwrap();
    assert_eq!(find(&here.folder), None);
}

#[test]
fn an_agent_that_breaks_down_says_why() {
    let here = Here::new();
    let why = here.say(Program::Kimi, "works", "break down", Does::Nothing).err().unwrap();
    assert!(why.starts_with("Kimi Code ended before its answer was complete") && why.contains("the disk is full"), "{why}");
}

#[test]
fn the_door_lists_every_agent_and_starts_none() {
    let all = list();
    assert_eq!(all.len(), Program::ALL.len());
    for row in &all {
        for name in ["id", "label", "program", "sign_in", "login", "logout", "accounts"] { assert!(row[name].is_string(), "{name}: {row}"); }
        assert!(row["installed"].is_boolean() && row["models"].is_array() && row["install"]["page"].is_string());
        assert_eq!(row["tried_with_an_account"], false);
    }
}

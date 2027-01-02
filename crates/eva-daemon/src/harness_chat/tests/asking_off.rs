//! The modes and "Allow everything" in Chat, through whole turns.
use super::*;
use crate::agent_spaces::access::Access;
use crate::agent_screen::Control;
use crate::approvals_exec::{answer_waiting, only_a_person, session_allow_target, Decider};
use crate::asking_off::Scope;
use eva_approvals::{reason, Boxes, Mode};

pub(super) struct Asks {
    pub f: ProjectFixture,
}

#[test]
fn native_chat_guides_only_connected_readers_and_tools_shared_with_this_chat() {
    use eva_plugins::{access::Rule, known::AccessChange, MemoryVault, OnlyFor};
    let chat = Asks::new();
    let dir = chat.f.db.data_dir();
    let store = PluginStore::with_default_catalog(&dir, MemoryVault::new()).unwrap();
    let loader = Arc::new(StorePluginLoader::new(store, Box::new(PathLookup)));
    let docs = loader.store.add_first_connection("context7", "Demo docs", &BTreeMap::new()).unwrap();
    let prompt = |thread: &str, web| {
        let (mut approval, _ui) = chat.context(thread);
        approval.cfg.web.enabled = web;
        let policy = crate::agent_spaces::plugin_policy(
            &approval.cfg, "eva", CapabilityLevel::Orchestrator, None, &dir, Some(thread),
        );
        let accounts = loader.chat_candidates(&policy);
        PluginSession::new(loader.clone(), accounts, Arc::default(), approval, Arc::default(), Arc::default(), "").system_prompt_block()
    };
    assert!(prompt("one", true).is_empty());
    loader.store.open_connection(&docs.id).unwrap();
    loader.store.set_only_for(&docs.id, Some(OnlyFor::Chat { agent: "eva".into(), thread: "one".into() })).unwrap();
    let offered = prompt("one", true);
    assert!(offered.contains("context7: For current library docs use resolve-library-id, then query-docs."));
    assert!(!offered.contains("Demo docs") && !offered.contains(&docs.id));
    assert!(prompt("another", true).is_empty());
    assert!(!prompt("one", false).contains("query-docs"));
    loader.store.change_access(&docs.id, &AccessChange {
        tools: BTreeMap::from([("query-docs".into(), Some(Rule::Off))]),
        ..AccessChange::default()
    }).unwrap();
    let restricted = prompt("one", true);
    assert!(restricted.contains("context7:") && !restricted.contains("query-docs"));

    // A restored reader account can predate the adapter on this computer.
    let path = loader.store.store_path();
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["accounts"][&docs.id]["service"] = json!("firecrawl-local");
    std::fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let missing = prompt("one", true);
    assert!(missing.contains("firecrawl-local:") && !missing.contains(eva_plugins::firecrawl_local::READ));
    let _ = std::fs::remove_dir_all(&chat.f.dir);
}

/// What a turn did: the cards it raised, and whether the command ran.
pub(super) struct Seen {
    pub cards: Vec<Value>,
    pub ran: bool,
    /// What the model got.
    pub sent: Vec<Value>,
}

impl Asks {
    pub(super) fn new() -> Self {
        let mut f = project_fixture("asking-off");
        crate::approvals_exec::init_schema(&f.db).unwrap();
        f.db.direct_chat = true;
        f.db.project_access = Access::Ask;
        at_balanced(&f.db);
        Self { f }
    }

    pub(super) fn chat(&self) -> String {
        chat_in_project(&self.f.db, "eva", &self.f.project)
    }

    /// Another chat in the project of `chat`. The window of the test's model holds only a few turns:
    /// after them the chat is shortened, and that request would take a reply meant for the turn.
    pub(super) fn another(&self, chat: &str) -> String {
        let project = crate::projects::project_for_turn(&self.f.db, chat).unwrap().unwrap().id;
        self.f.db.create_thread_in_project("eva", "Another chat", Some(&project)).unwrap().id
    }

    /// One turn in which the model runs `lines`, one after the other. `on_card` answers a card.
    pub(super) fn turn(&self, db: &EvaDb, thread: &str, lines: &[&str], on_card: &dyn Fn(&EvaConfig, &str)) -> Seen {
        self.turn_of("local-owner", db, thread, lines, on_card)
    }

    fn turn_of(&self, actor: &str, db: &EvaDb, thread: &str, lines: &[&str], on_card: &dyn Fn(&EvaConfig, &str)) -> Seen {
        let mut replies = lines
            .iter()
            .enumerate()
            .map(|(n, line)| match line.split_once(' ') {
                // `write_file {…}`: a call of that tool.
                Some((tool @ ("write_file" | "edit_file" | "read_file" | "run_command"), arguments)) => sse_tool_call(&format!("c{n}"), tool, arguments),
                _ => sse_tool_call(&format!("c{n}"), "run_command", &json!({"program":"sh","args":["-c",line]}).to_string()),
            })
            .collect::<Vec<_>>();
        replies.push(sse_text("Finished."));
        let (url, sent) = spawn_scripted_openai(replies);
        let f = &self.f;
        let cfg = make_test_cfg(&url, &f.ws, &f.dir.join("no-workbench"), &f.repo);
        let id = crate::projects::project_for_turn(db, thread).unwrap().unwrap().id;
        let extras = HarnessTurnExtras { editing_project: Some(id), chat_mode: Some("freeform".into()), ..Default::default() };
        let cards = std::cell::RefCell::new(Vec::new());
        let progress = |stage: &str, _: &str, id: Option<&str>| {
            if stage == "approval" {
                cards.borrow_mut().push(payload(db, id.unwrap()));
                on_card(&cfg, id.unwrap());
            }
        };
        let turn = format!("t-{}", uuid::Uuid::new_v4().simple());
        run_harness_turn_with_env_and_extras(
            &cfg, db, &dot_with_cap("eva", "orchestrator"), "eva", thread, &turn, actor, "Go",
            &progress, &no_delta, &AtomicBool::new(false), None, &BinEnv::default(), extras,
        )
        .unwrap();
        let sent = sent.lock().unwrap().clone();
        Seen { cards: cards.into_inner(), ran: std::fs::remove_file(f.project.join("made.txt")).is_ok(), sent }
    }

    /// One question about a click on the agent's screen, in a turn of the owner. Gives back the
    /// answer and the card, if there was one. `on_card` decides the card.
    fn click(&self, thread: &str, view: &Value, on_card: &dyn Fn(&str)) -> (ApprovalOutcome, Option<Value>) {
        let (answer, card, _) = self.click_and_words(thread, view, on_card);
        (answer, card)
    }

    fn context(&self, thread: &str) -> (ApprovalContext, mpsc::Receiver<UiMsg>) {
        let (ui_tx, ui) = mpsc::channel();
        let approvals = ApprovalContext {
            cfg: EvaConfig::default(),
            actor: "local-owner".into(),
            db: self.f.db.clone(),
            dot_id: "eva".into(),
            thread_id: thread.into(),
            turn_id: format!("t-{}", uuid::Uuid::new_v4().simple()),
            workspace_path: self.f.ws.clone(),
            wait_timeout: Duration::from_secs(20),
            cancel: Arc::new(AtomicBool::new(false)),
            ui_tx,
            notices: Default::default(),
            timed_out: Default::default(),
            state: Default::default(),
            lane_read_only: Default::default(),
            access: self.f.db.project_access,
            tg_override: None,
        };
        (approvals, ui)
    }

    /// The same, with the words of the person that the judge reads for the next step of this turn.
    fn click_and_words(&self, thread: &str, view: &Value, on_card: &dyn Fn(&str)) -> (ApprovalOutcome, Option<Value>, Vec<String>) {
        let (approvals, ui) = self.context(thread);
        let title = "Click \"Next\" (button) on www.example.com";
        let prompt = ApprovalPrompt {
            tool: "agent_screen".into(),
            event_tool_name: "agent_screen".into(),
            title: title.into(),
            action_label: title.into(),
            summary: title.into(),
            body: title.into(),
            detail: String::new(),
            fingerprint: "screen:next".into(),
            step_key: "screen:next".into(),
            session_allow: Some((CLICKS.into(), "clicks on www.example.com".into())),
            facts: card::Facts::new(eva_approvals::Step::new(eva_approvals::Kind::Acts).with(Some(reason::PAGE_STEP)), reason::PAGE_STEP),
        };
        let (control, _take_over) = Control::scripted(|_| json!({"ok":true}));
        std::thread::scope(|scope| {
            let asked = scope.spawn(move || {
                let answer = approvals.ask_about(prompt, None, Some((&control, view.clone()))).0;
                (answer, approvals.they_said())
            });
            // The channel closes when Eva answered without a card.
            let card = ui.iter().find_map(|said| match said {
                UiMsg::Progress(stage, _, Some(id)) if stage == "approval" => Some(id),
                _ => None,
            });
            let shown = card.map(|id| {
                on_card(&id);
                payload(&self.f.db, &id)
            });
            let (answer, words) = asked.join().unwrap();
            (answer, shown, words)
        })
    }

    fn refuse(&self) -> impl Fn(&EvaConfig, &str) + '_ {
        |cfg, id| {
            let who = Decider { actor: "owner".into(), via: "test".into() };
            crate::approvals_exec::decide(cfg, &self.f.db, id, false, None, &who, None).unwrap();
        }
    }
}

pub(super) fn payload(db: &EvaDb, id: &str) -> Value {
    let card = db.list_approvals(50).unwrap().into_iter().find(|card| card.id == id).unwrap();
    serde_json::from_str(&card.action_payload_json).unwrap()
}

fn status(db: &EvaDb, id: &str) -> String {
    db.get_approval(id).unwrap().unwrap().status
}

/// "Allow everything" as it is first offered.
const ALL: Mode = Mode::Everything(Boxes { in_my_name: true, deletes: true });
const CLICKS: &str = "screen:click:https://www.example.com";
const MAKES: &str = "echo hi > made.txt";

/// Words typed with a no are the person's. What Eva notes herself about a button in Telegram is not.
#[test]
fn only_typed_words_with_a_no_become_a_message_of_the_person_and_the_judge_reads_them() {
    let asks = Asks::new();
    let db = asks.f.db.clone();
    let chat = asks.chat();
    let typed = "keep the file, use git status";
    let no = |cfg: &EvaConfig, id: &str, note: &str| {
        let who = Decider { actor: "owner".into(), via: "test".into() };
        crate::approvals_exec::decide(cfg, &db, id, false, Some(note), &who, None).unwrap();
    };
    let view = json!({"url": "https://www.example.com"});
    for (note, words) in [(typed, vec![typed]), (crate::approvals_exec::VIA_TELEGRAM, Vec::new())] {
        let seen = asks.turn(&db, &asks.another(&chat), &[MAKES], &|cfg, id| no(cfg, id, note));
        assert!(!seen.ran && seen.cards.len() == 1);
        let last = seen.sent.last().unwrap()["messages"].as_array().unwrap().last().unwrap().clone();
        let expected = words.iter().map(|words| format!("I said no to that step. {words}")).next();
        assert_eq!(last["role"], if expected.is_some() { "user" } else { "tool" }, "{last}");
        assert!(expected.is_none_or(|said| last["content"] == said.as_str()) && !last.to_string().contains("via Telegram"), "{last}");
        let (answer, _, said) = asks.click_and_words(&asks.another(&chat), &view, &|id| no(&EvaConfig::default(), id, note));
        let why = words.iter().map(|words| format!("{}{words}", eva_harness::SAID_NO_AND)).next();
        assert_eq!((answer, said), (ApprovalOutcome::Declined(why), words.iter().map(|w| w.to_string()).collect()));
    }
}

#[cfg(unix)]
#[test]
fn it_covers_one_chat_and_only_turns_of_its_owner() {
    let asks = Asks::new();
    let (db, one) = (&asks.f.db, asks.chat());
    let two = asks.another(&one);
    let seen = asks.turn(db, &one, &[MAKES], &asks.refuse());
    assert!(!seen.ran);
    let card = &seen.cards[0];
    assert_eq!((&card["covered"], &card["command"]), (&json!(true), &json!(MAKES)), "{card}");
    assert_eq!(card["folder"], json!(asks.f.project.display().to_string()));
    assert_eq!(card["why"], json!(card::asks_in(Mode::Changes)));

    db.stop_asking(&Scope::chat("eva", &one), "local-owner", Default::default()).unwrap();
    let seen = asks.turn(db, &one, &[MAKES], &asks.refuse());
    assert!(seen.ran && seen.cards.is_empty(), "{:?}", seen.cards);
    let kept = db.asking_state(&Scope::chat("eva", &one)).unwrap();
    assert_eq!((&kept["allowed_count"], &kept["allowed"][0]["what"]), (&json!(1), &json!(MAKES)));

    let seen = asks.turn(db, &two, &[MAKES], &asks.refuse());
    assert!(!seen.ran && seen.cards.len() == 1, "another chat still asks");

    // The same chat, but nobody at this computer started the turn: a routine, a phone, Telegram.
    let mut elsewhere = db.clone();
    elsewhere.direct_chat = false;
    let seen = asks.turn(&elsewhere, &one, &[MAKES], &asks.refuse());
    assert!(!seen.ran && seen.cards.len() == 1, "a turn from elsewhere still asks");
    assert_eq!(seen.cards[0]["covered"], false);

    // A verified, deliberately enabled hosted turn can run a project step.
    // The local allowance and a phone using the very same chat cannot grant it.
    eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
    let mut hub = elsewhere.clone();
    hub.hub_chat = true;
    hub.hosted_mode_owner = Some("hosted-chat:owner@example.com".into());
    let remote = asks.another(&one);
    hub.stop_asking(&Scope::chat("eva", &remote), hub.hosted_mode_owner.as_deref().unwrap(), Default::default()).unwrap();
    let seen = asks.turn(&hub, &remote, &[MAKES], &asks.refuse());
    assert!(seen.ran && seen.cards.is_empty(), "{:?}", seen.cards);
    assert!(!asks.turn(&elsewhere, &remote, &[MAKES], &asks.refuse()).ran);

    let three = asks.another(&one);
    db.stop_asking(&Scope::chat("eva", &three), "local-owner", Default::default()).unwrap();
    assert!(asks.turn(db, &three, &[MAKES], &asks.refuse()).ran);
    assert!(db.ask_again(&Scope::chat("eva", &three)));
    let seen = asks.turn(db, &three, &[MAKES], &asks.refuse());
    assert!(!seen.ran && seen.cards.len() == 1, "it asks again when the owner says so");
}

/// As in Work: only the first time, only in Smart, and only when nothing else is to be asked.
#[cfg(unix)]
#[test]
fn a_file_in_tmp_first_gets_a_better_way_and_the_same_line_again_asks() {
    let asks = Asks::new();
    let one = asks.chat();
    let mut smart = asks.f.db.clone();
    smart.project_access = Access::Smart;
    let file = format!("/tmp/eva-test-{}", uuid::Uuid::new_v4().simple());
    let line = format!("echo hi > {file}");
    let seen = asks.turn(&smart, &one, &[&line], &asks.refuse());
    assert!(seen.cards.is_empty(), "{:?}", seen.cards);
    let seen = asks.turn(&smart, &one, &[&line, &line], &asks.refuse());
    assert_eq!(seen.cards.len(), 1, "the same line again asks");
    let two = asks.another(&one);
    assert_eq!(asks.turn(&asks.f.db, &two, &[&line], &asks.refuse()).cards.len(), 1, "who wants to be asked is asked");
    let more = format!("{line}; true || git push");
    assert_eq!(asks.turn(&smart, &two, &[&more], &asks.refuse()).cards.len(), 1);
    assert!(!Path::new(&file).exists(), "nothing ran");
}

/// As a command would: in Smart a file there is read alone and changed after a yes, in "Allow
/// everything" both go alone, and where every change asks the tools stay in the project.
#[test]
fn the_file_tools_reach_a_second_folder_as_far_as_the_mode_lets_a_command() {
    let asks = Asks::new();
    let papers = asks.f.dir.join("papers");
    std::fs::create_dir(&papers).unwrap();
    std::fs::write(papers.join("one.txt"), "one").unwrap();
    let mut smart = asks.f.db.clone();
    smart.project_access = Access::Smart;
    let one = asks.chat();
    let write = |to: &str| format!("write_file {}", json!({"path": to, "content": "two"}));
    let seen = asks.turn(&smart, &one, &["read_file {\"path\":\"../papers/one.txt\"}", &write("../papers/two.txt")], &asks.refuse());
    assert_eq!(seen.cards.len(), 1, "only the change asks: {:?}", seen.cards);
    assert!(seen.cards[0].to_string().contains("two.txt") && !papers.join("two.txt").exists());

    let two = asks.another(&one);
    asks.turn(&asks.f.db, &two, &[&write("../papers/two.txt")], &asks.refuse());
    assert!(!papers.join("two.txt").exists());
    asks.f.db.stop_asking(&Scope::chat("eva", &two), "local-owner", Default::default()).unwrap();
    let seen = asks.turn(&asks.f.db, &two, &[&write("../papers/two.txt")], &asks.refuse());
    assert!(seen.cards.is_empty() && std::fs::read_to_string(papers.join("two.txt")).unwrap() == "two", "{:?}", seen.cards);
}

#[cfg(unix)]
#[test]
fn its_two_groups_still_ask_until_the_person_switches_them_off() {
    let asks = Asks::new();
    let (db, first) = (&asks.f.db, asks.chat());
    // Nothing here could do harm in the empty folder of a test, even if a check failed and it ran.
    let (publishes, deletes) = ("true || npm publish; echo hi > made.txt", "true || git push --force; echo hi > made.txt");
    for (boxes, asked) in [
        (Boxes { in_my_name: true, deletes: true }, [true, true]),
        (Boxes { in_my_name: true, deletes: false }, [true, false]),
        (Boxes { in_my_name: false, deletes: true }, [false, true]),
        (Boxes { in_my_name: false, deletes: false }, [false, false]),
    ] {
        let one = asks.another(&first);
        db.stop_asking(&Scope::chat("eva", &one), "local-owner", boxes).unwrap();
        for (line, asked) in [publishes, deletes].into_iter().zip(asked) {
            let seen = asks.turn(db, &one, &[line], &asks.refuse());
            assert_eq!((seen.cards.len(), seen.ran), (usize::from(asked), !asked), "{line} {boxes:?}");
            if let Some(card) = seen.cards.first() {
                assert!(card["covered"] == false && card["session_allow_key"].is_null(), "{card}");
                assert!(card["why"].as_str().is_some_and(|why| why != card::ASKS), "{card}");
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn what_no_mode_allows_is_refused_without_a_card() {
    let asks = Asks::new();
    let (db, one) = (&asks.f.db, asks.chat());
    for on in [false, true] {
        if on {
            let none = Boxes { in_my_name: false, deletes: false };
            db.stop_asking(&Scope::chat("eva", &one), "local-owner", none).unwrap();
        }
        // The line would first make the file, so a refusal of the whole line shows.
        for line in ["echo hi > made.txt; false && eva level turbo", "echo hi > made.txt; false && rm -rf ~"] {
            let seen = asks.turn(db, &one, &[line], &asks.refuse());
            assert!(seen.cards.is_empty() && !seen.ran, "{on} {line} {:?}", seen.cards);
        }
    }
    assert!(db.list_audit(80).unwrap().iter().any(|entry| entry.action == "step_refused"));
}

#[cfg(unix)]
#[test]
fn a_delayed_smart_choice_cannot_answer_after_strict_takes_over() {
    let asks = Asks::new();
    let (db, one) = (&asks.f.db, asks.chat());
    let scope = Scope::chat("eva", &one);
    let seen = asks.turn(db, &one, &[MAKES], &|cfg, id| {
        db.chosen_access.choose(&scope, Access::Smart);
        db.chosen_access.choose(&scope, Access::Strict);
        answer_waiting(db, &scope, Mode::Smart);
        assert_eq!(status(db, id), "pending");
        asks.refuse()(cfg, id);
    });
    assert!(!seen.ran && seen.cards.len() == 1);
}

#[test]
fn slack_guidance_follows_each_accounts_mode_without_sharing_its_label() {
    let asks = Asks::new();
    let store = PluginStore::with_default_catalog(asks.f.db.data_dir(), eva_plugins::MemoryVault::new()).unwrap();
    let id = store.save_account("slack", "Private label", &BTreeMap::new(),
        &BTreeMap::from([("bot_token".into(), "fixture".into())]), None, &[]).unwrap().id;
    store.open_connection(&id).unwrap();
    let loader = StorePluginLoader::new(store, Box::new(PathLookup));
    let line = || loader.chat_candidates(&PluginSelection::CatalogOnly(vec![id.clone()]))[0].catalogue_line.clone();
    assert!(line().contains("Slack access") && !line().contains("Private label"));
    loader.store.set_read_only(&id, false).unwrap();
    assert!(line().contains("conversations_add_message") && !line().contains("Private label"));
}

#[test]
fn allow_everything_covers_new_slack_reads_without_turning_on_an_off_tool() {
    use eva_plugins::{access::Rule, known::AccessChange, MemoryVault};
    let asks = Asks::new();
    let (db, chat) = (&asks.f.db, asks.chat());
    let store = PluginStore::with_default_catalog(db.data_dir(), MemoryVault::new()).unwrap();
    let id = store.save_account("slack", "Team", &BTreeMap::new(),
        &BTreeMap::from([("bot_token".into(), "fixture".into())]), None, &[]).unwrap().id;
    store.open_connection(&id).unwrap();
    store.saw_tools(&id, &[]).unwrap();
    let methods = ["channels_me", "conversations_history", "conversations_replies"].map(|name| {
        serde_json::from_value::<McpToolDef>(json!({"name": name,
            "annotations": {"readOnlyHint":true, "destructiveHint":true},
            "inputSchema":{"type":"object", "properties":{"cursor":{"type":"string"}, "channel_id":{"type":"string"}}}})).unwrap()
    });
    let seen = store.saw_tools(&id, &methods).unwrap();
    assert!(seen.known.tools.iter().all(|tool| tool.fresh()));
    store.change_access(&id, &AccessChange {
        tools: BTreeMap::from([("conversations_replies".into(), Some(Rule::Off))]), ..Default::default()
    }).unwrap();
    let loader = Arc::new(StorePluginLoader::new(store, Box::new(PathLookup)));
    let candidates = loader.chat_candidates(&PluginSelection::CatalogOnly(vec![id]));
    let account = candidates[0].clone();
    db.stop_asking(&Scope::chat("eva", &chat), "local-owner", Boxes { in_my_name: true, deletes: true }).unwrap();
    let (mut ctx, ui) = asks.context(&chat);
    ctx.wait_timeout = Duration::from_secs(1);
    ctx.workspace_path.clone_from(&asks.f.project);
    assert_eq!(ctx.mode(), ALL);
    let session = PluginSession::new(loader, candidates, Arc::default(), ctx, Arc::default(), Arc::default(), "");
    let call = |index: usize, args| session.allowed(&account, &methods[index], &args, &AtomicBool::new(false));
    call(0, json!({})).unwrap();
    for cursor in ["one", "two"] {
        call(1, json!({"channel_id":"demo", "cursor":cursor})).unwrap();
    }
    assert!(call(2, json!({"channel_id":"demo"})).is_err());
    assert!(!ui.try_iter().any(|m| matches!(m, UiMsg::Progress(stage, _, _) if stage == "approval")));
}

#[test]
fn smart_and_hosted_chat_repeat_only_the_connected_reads_the_owner_saw() {
    use crate::approvals_exec::{api_decide, DecisionInput, ExecState};
    use axum::{extract::{Path as Id, State}, http::{HeaderMap, StatusCode}, Json};
    use eva_plugins::{access::Rule, known::AccessChange, MemoryVault};
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for (direct, access, owner) in [
        (true, Access::Smart, "owner@example.com"),
        (false, Access::Each, "owner@example.com"),
        (false, Access::Each, "local-owner"),
    ] {
        let mut asks = Asks::new();
        asks.f.db.direct_chat = direct;
        asks.f.db.project_access = access;
        let (db, chat) = (&asks.f.db, asks.chat());
        let store = PluginStore::with_default_catalog(&db.data_dir(), MemoryVault::new()).unwrap();
        let loader = Arc::new(StorePluginLoader::new(store, Box::new(PathLookup)));
        let id = loader.store.save_account("slack", "Team", &BTreeMap::new(),
            &BTreeMap::from([("bot_token".into(), "fixture".into())]), None, &[]).unwrap().id;
        let methods: Vec<McpToolDef> = ["channels_me", "conversations_history", "conversations_replies"].map(|name| {
            serde_json::from_value(json!({"name": name, "annotations": {"readOnlyHint":true, "destructiveHint":true},
                "inputSchema":{"type":"object", "properties":{"cursor":{"type":"string"}}}})).unwrap()
        }).into();
        let named = owner != "local-owner";
        if !named {
            // An account first seen with the old classification has a different
            // fingerprint when the corrected list arrives.
            let mut older = methods.clone();
            for def in &mut older { def.annotations.as_mut().unwrap().read_only_hint = Some(false); }
            loader.store.saw_tools(&id, &older).unwrap();
        }
        loader.store.saw_tools(&id, &methods).unwrap();
        loader.store.change_access(&id, &AccessChange {
            groups: BTreeMap::from([(eva_plugins::sort::Group::Reads, Rule::Ask)]), ..Default::default()
        }).unwrap();
        let other = "reviewer@example.com";
        let run = |thread: &str, actor: &str, count: usize, remember: bool| {
            let (mut ctx, ui) = asks.context(thread);
            ctx.cfg.server.cf_access_allowed_emails = if named { vec![owner.into(), other.into()] } else { vec![] };
            ctx.actor = actor.into();
            ctx.workspace_path.clone_from(&asks.f.project);
            let state = ExecState { cfg: Arc::new(ctx.cfg.clone()), db: db.clone(), env: None };
            let candidates = loader.chat_candidates(&PluginSelection::CatalogOnly(vec![id.clone()]));
            let account = candidates[0].clone();
            let session = PluginSession::new(loader.clone(), candidates, Arc::default(), ctx, Arc::default(), Arc::default(), "");
            let mut cards = 0;
            std::thread::scope(|scope| {
                let defs = &methods;
                let calls = scope.spawn(move || {
                    for n in 0..count {
                        let args = json!({"cursor":format!("page-{n}")});
                        session.allowed(&account, &defs[n.min(1)], &args, &AtomicBool::new(false)).unwrap();
                    }
                });
                for msg in ui {
                    let UiMsg::Progress(stage, _, Some(id)) = msg else { continue };
                    if stage != "approval" { continue }
                    cards += 1;
                    let card = payload(db, &id);
                    assert_eq!(card["session_allow_key"], "scoped");
                    assert_eq!(card["why"], if named { reason::PLUGIN_READS } else { reason::PLUGIN_NEW });
                    assert_eq!(card["app"]["read_scope"], card["session_allow_label"]);
                    assert!(card["session_allow_label"].as_str().unwrap().contains("channels, history, thread replies"));
                    assert!(card["app"]["always"].as_str().unwrap().is_empty());
                    let decide = |person: &str, scope: Option<&str>| {
                        let mut headers = HeaderMap::new();
                        if !direct { headers.insert("x-forwarded-for", "192.0.2.10".parse().unwrap()); }
                        if named { headers.insert("cf-access-authenticated-user-email", person.parse().unwrap()); }
                        let body = DecisionInput { decision:"approve".into(), note:None, overrides:None, scope:scope.map(str::to_string), allow_session:None };
                        runtime.block_on(api_decide(State(state.clone()), None, headers, Id(id.clone()), Json(body)))
                    };
                    if remember {
                        if named { assert_eq!(decide(other, Some("reads")).status(), StatusCode::FORBIDDEN); }
                        assert_eq!(decide(actor, Some("session")).status(), StatusCode::CONFLICT);
                    }
                    let response = decide(actor, remember.then_some("reads"));
                    assert_eq!(response.status(), StatusCode::OK);
                    let bytes = runtime.block_on(axum::body::to_bytes(response.into_body(), 32768)).unwrap();
                    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["session_allowed"] == true, remember);
                }
                calls.join().unwrap();
            });
            cards
        };
        assert_eq!(run(&chat, owner, 36, true), 1);
        assert_eq!(run(&chat, owner, 2, false), 0);
        if named { assert_eq!(run(&chat, other, 1, false), 1); }
        assert_eq!(run(&asks.another(&chat), owner, 1, false), 1);
        db.ask_again(&Scope::chat("eva", &chat));
        assert_eq!(run(&chat, owner, 2, false), 2);
    }
}

#[test]
fn web_permission_covers_only_public_lookups_until_ask() {
    let mut asks = Asks::new();
    asks.f.db.project_access = Access::Strict;
    let (db, chat) = (&asks.f.db, asks.chat());
    let check = |tool: &str, arguments: Value, always: bool| {
        let (mut ctx, ui) = asks.context(&chat);
        ctx.workspace_path.clone_from(&asks.f.project);
        let step = crate::modes::judge(db, tool, &arguments, &ctx.workspace_path);
        let req = ApprovalRequest { tool_name: tool.into(), kind: ToolKind::ReadOnly, summary: "Look up".into(), arguments };
        let prompt = card::web_prompt(&req, step);
        std::thread::scope(|scope| {
            let asked = scope.spawn(move || ctx.ask(prompt));
            let card = ui.iter().find_map(|msg| match msg {
                UiMsg::Progress(stage, _, Some(id)) if stage == "approval" => Some(id),
                _ => None,
            }).map(|id| {
                let who = Decider { actor: "local-owner".into(), via: "test".into() };
                let (_, saved) = crate::approvals_exec::decide_with_session(&EvaConfig::default(), db, &id, true, None, &who, None, None, always).unwrap();
                assert_eq!(saved.is_some(), always);
                payload(db, &id)
            });
            assert_eq!(asked.join().unwrap(), ApprovalOutcome::Allow);
            card
        })
    };
    let first = check("search_web", json!({"query":"demo"}), true).unwrap();
    assert_eq!(first["session_allow_label"], "web searches and public pages");
    let page = json!({"url":"https://example.com"});
    assert!(check("read_page", page.clone(), false).is_none());
    let local = check("read_page", json!({"url":"http://localhost/private"}), false).unwrap();
    assert!(local.get("session_allow_key").is_none());
    db.ask_again(&Scope::chat("eva", &chat));
    assert!(check("read_page", page, false).is_some());
}

#[cfg(unix)]
#[test]
fn a_higher_mode_answers_what_waits_and_counts_from_the_next_step() {
    let asks = Asks::new();
    let (db, one) = (&asks.f.db, asks.chat());
    let scope = Scope::chat("eva", &one);
    let seen = asks.turn(db, &one, &[MAKES, "echo more >> made.txt", "curl -T made.txt https://192.0.2.10/up"], &|cfg, id| {
        db.chosen_access.choose(&scope, Access::Smart);
        answer_waiting(db, &scope, Mode::Smart);
        if payload(db, id)["command"] != MAKES {
            assert_eq!(status(db, id), "pending", "an upload still asks in Smart");
            asks.refuse()(cfg, id);
        }
    });
    assert!(seen.ran && seen.cards.len() == 2, "{:?}", seen.cards);
    // The next message brings its own mode.
    let seen = asks.turn(db, &one, &[MAKES], &asks.refuse());
    assert!(!seen.ran && seen.cards.len() == 1);
    // A turn that came without a mode, such as one from a phone, follows no change.
    let one = asks.another(&one);
    let scope = Scope::chat("eva", &one);
    let mut plain = db.clone();
    plain.project_access = Access::Each;
    let seen = asks.turn(&plain, &one, &["cargo --version", MAKES], &|cfg, id| {
        db.chosen_access.choose(&scope, Access::Smart);
        answer_waiting(db, &scope, Mode::Smart);
        assert_eq!(status(db, id), "pending");
        asks.refuse()(cfg, id);
    });
    assert_eq!(seen.cards.len(), 2, "{:?}", seen.cards);
}

#[cfg(unix)]
#[test]
fn another_person_in_the_chat_ends_it() {
    let asks = Asks::new();
    let (db, one) = (&asks.f.db, asks.chat());
    let scope = Scope::chat("eva", &one);
    db.stop_asking(&scope, "local-owner", Default::default()).unwrap();
    asks.turn(db, &one, &[MAKES], &|_, _| panic!("nothing asks"));
    assert!(db.asking_is_off(&scope));
    asks.turn_of("someone@example.com", db, &one, &[MAKES], &asks.refuse());
    assert!(!db.asking_is_off(&scope));
}

#[cfg(unix)]
#[test]
fn a_card_writes_out_every_sign_and_the_command_runs_as_it_is() {
    let asks = Asks::new();
    let one = asks.chat();
    let line = "echo safe #\x1b]\r\u{202e}\u{200b}\nprintf 'a\u{200b}b' > made.txt && grep -q 'a\u{200b}b' made.txt || rm made.txt";
    let written = "echo safe #\\x1b]\\x0d<U+202E><U+200B>\nprintf 'a<U+200B>b' > made.txt && grep -q 'a<U+200B>b' made.txt || rm made.txt";
    let seen = asks.turn(&asks.f.db, &one, &[line], &|cfg, id| {
        let card = asks.f.db.get_approval(id).unwrap().unwrap();
        assert!(card.body.contains(written), "{:?}", card.body);
        let who = Decider { actor: "owner".into(), via: "test".into() };
        crate::approvals_exec::decide(cfg, &asks.f.db, id, true, None, &who, None).unwrap();
    });
    assert_eq!(seen.cards[0]["command"], written);
    assert!(!seen.cards[0].to_string().contains(['\u{202e}', '\u{200b}']), "{}", seen.cards[0]);
    assert!(seen.ran, "what runs is the command itself");
}

#[cfg(unix)]
#[test]
fn turning_it_on_answers_the_card_that_waits_and_the_next_ones() {
    let asks = Asks::new();
    let one = asks.chat();
    let db = &asks.f.db;
    let scope = Scope::chat("eva", &one);
    let seen = asks.turn(db, &one, &[MAKES, "echo more >> made.txt"], &|_, _| {
        db.stop_asking(&scope, "local-owner", Default::default()).unwrap();
        answer_waiting(db, &scope, ALL);
    });
    assert!(seen.ran && seen.cards.len() == 1, "{:?}", seen.cards);
    assert_eq!(db.asking_state(&scope).unwrap()["allowed_count"], 2);
    let card = &db.list_approvals(5).unwrap()[0];
    assert_eq!((card.status.as_str(), card.decision_note.as_deref()), ("approved", Some(crate::approvals_exec::AUTO_NOTE)));

    // A card that is never covered keeps waiting for a person.
    let seen = asks.turn(db, &one, &["git push --force"], &|cfg, id| {
        answer_waiting(db, &scope, ALL);
        assert_eq!(db.list_approvals(5).unwrap().iter().find(|card| card.id == id).unwrap().status, "pending");
        asks.refuse()(cfg, id);
    });
    assert_eq!(seen.cards.len(), 1);
}

#[test]
fn a_check_for_a_person_is_never_answered_by_a_permission() {
    let asks = Asks::new();
    let (db, one) = (&asks.f.db, asks.chat());
    let scope = Scope::chat("eva", &one);
    let page = json!({"site":"www.example.com"});
    let check = json!({"site":"www.example.com","robot":"reCAPTCHA"});
    let who = Decider { actor: "owner".into(), via: "test".into() };
    let person = |id: &str| {
        answer_waiting(db, &scope, ALL);
        assert_eq!(status(db, id), "pending", "only a person answers");
        crate::approvals_exec::decide_with_session(&EvaConfig::default(), db, id, true, None, &who, None, None, true).unwrap();
    };
    let nobody = |id: &str| panic!("a person was asked: {}", payload(db, id));

    // The person allowed clicks on this site, then everything. A page goes on, its check waits.
    let permissions: [&dyn Fn(); 2] = [
        &|| db.add_chat_session_allow("eva", &one, CLICKS, "clicks on www.example.com").unwrap(),
        &|| db.stop_asking(&scope, "local-owner", Default::default()).unwrap(),
    ];
    for permit in permissions {
        permit();
        assert_eq!(asks.click(&one, &page, &nobody), (ApprovalOutcome::Allow, None));
        let (answer, card) = asks.click(&one, &check, &person);
        let card = card.expect("the check waits for a person");
        assert_eq!(answer, ApprovalOutcome::Allow, "the person's own yes counts");
        assert_eq!((&card["covered"], &card["session_allow_key"]), (&json!(false), &Value::Null), "{card}");
        db.clear_chat_session_allows("eva", &one, None).unwrap();
    }
    assert!(!db.has_chat_session_allow("eva", &one, CLICKS), "a yes to a check is never remembered");

    // Even a card that says it is covered and can be remembered stays with the person.
    for (screen, answered) in [(&page, "approved"), (&check, "pending")] {
        let card = json!({"tool":"agent_screen","summary":"Click","dot_id":"eva","thread_id":one,"covered":true,
            "step":eva_approvals::Step::new(eva_approvals::Kind::Acts).saved(),
            "session_allow_key":CLICKS,"session_allow_label":"clicks","screen":screen});
        let id = db.create_harness_approval("eva", "Click", "Click", &card.to_string()).unwrap();
        let _waits = crate::approvals_exec::register_harness_waiter(&id, "t", "click");
        answer_waiting(db, &scope, ALL);
        assert_eq!(status(db, &id), answered);
        let card = db.get_approval(&id).unwrap().unwrap();
        assert_eq!(session_allow_target(&card).is_none(), only_a_person(screen));
        crate::approvals_exec::unregister_harness_waiter(&id);
    }
}

#[cfg(unix)]
#[test]
fn a_routine_never_inherits_it_even_in_the_same_chat() {
    let asks = Asks::new();
    let db = &asks.f.db;
    let scope = Scope::chat("forge", "one");
    db.stop_asking(&scope, "local-owner", Default::default()).unwrap();
    assert!(db.chat_goes_on("forge", "one").is_some(), "a message from its owner would go on");
    let made = asks.f.ws.join("made.txt");
    let (url, _) = spawn_scripted_openai(vec![
        sse_tool_call("c0", "run_command", &json!({"program":"sh","args":["-c",format!("echo hi > {}", made.display())]}).to_string()),
        sse_text("Finished."),
    ]);
    let cfg = make_test_cfg(&url, &asks.f.ws, &asks.f.dir.join("no-workbench"), &asks.f.repo);
    let run = run_routine_harness_turn_with_env(
        &cfg, db, &dot_with_cap("forge", "worktree_write"), "one", "run-1", "Go", "", &[], Reading::default(), 6,
        &AtomicBool::new(false), None, &BinEnv::default(),
    )
    .unwrap();
    assert_eq!(run.refused.len(), 1, "{:?}", run.refused);
    assert!(!made.exists() && db.list_approvals(5).unwrap().is_empty());
    assert_eq!(db.asking_state(&scope).unwrap()["allowed_count"], 0);
}

#[cfg(unix)]
#[test]
fn scoped_folder_write_grant_covers_repeats_in_same_project_and_blocks_cross_folder_links_secrets_and_legacy_keys() {
    let asks = Asks::new();
    let (db, one) = (&asks.f.db, asks.chat());
    let two = asks.another(&one);
    let proj = crate::projects::canonicalize_clean(&asks.f.project).unwrap();

    // Sibling folder outside the project, plus a symlink inside the project pointing outside.
    let other_dir = asks.f.dir.join("other-project");
    std::fs::create_dir_all(&other_dir).unwrap();
    let other_dir = crate::projects::canonicalize_clean(&other_dir).unwrap();
    let link_path = proj.join("escape.txt");
    std::os::unix::fs::symlink(other_dir.join("escaped.txt"), &link_path).unwrap();
    std::fs::create_dir_all(proj.join(".git")).unwrap();
    std::fs::create_dir_all(proj.join(".github/workflows")).unwrap();

    // Pre-seed legacy broad DB keys and an independent explicit plugin/web allowance.
    db.add_chat_session_allow("eva", &one, "tool:write_file", "file writes").unwrap();
    db.add_chat_session_allow("eva", &one, "tool:edit_file", "file edits").unwrap();
    db.add_chat_session_allow("eva", &one, "cmd:git", "git commands").unwrap();
    db.add_chat_session_allow("eva", &one, "web", "looking things up on the web").unwrap();
    db.add_chat_session_allow("eva", &one, "plugin:demo:list_items", "Demo: List items").unwrap();

    // Synthetic real-looking key constructed at runtime so secret scanners never flag the fixture.
    let synthetic_secret = format!("{}{}", "sk-", "q7Rk2mVx9TbLz4Wc8NpJs5Hd3FyGa6");

    let approve_session = |cfg: &EvaConfig, id: &str| {
        let who = Decider { actor: "local-owner".into(), via: "test".into() };
        crate::approvals_exec::decide_with_session(cfg, db, id, true, None, &who, None, None, true).unwrap();
    };

    let sample_args = json!({"path": "first.txt", "content": "alpha\n"});
    let sample_grant = eva_approvals::scoped_grant(
        "write_file",
        &sample_args,
        &eva_approvals::judge_call("write_file", &sample_args, &proj),
        &proj,
        &[],
    )
    .unwrap();
    let expected_label = format!("file changes in {}", proj.display());

    // 1) First ordinary write asks despite legacy tool:write_file key; card carries plain label only.
    let write_first = format!("write_file {}", json!({"path": "first.txt", "content": "alpha\n"}));
    let seen = asks.turn(db, &one, &[&write_first], &approve_session);
    assert_eq!(seen.cards.len(), 1, "legacy DB key must not auto-allow: {:?}", seen.cards);
    assert_eq!(seen.cards[0]["session_allow_key"], SCOPED_CARD_KEY);
    assert_eq!(seen.cards[0]["session_allow_label"], expected_label);
    assert!(
        !seen.cards[0].to_string().contains(&sample_grant.session_key()),
        "card must not leak private DB key details: {}",
        seen.cards[0]
    );
    assert_eq!(std::fs::read_to_string(proj.join("first.txt")).unwrap(), "alpha\n");

    // 2) Within-scope repeats (write_file + edit_file) in the same verified project, chat, and mode auto-allow.
    let write_second = format!("write_file {}", json!({"path": "second.txt", "content": "beta\n"}));
    let edit_first = format!("edit_file {}", json!({"path": "first.txt", "old_text": "alpha", "new_text": "gamma"}));
    let seen = asks.turn(db, &one, &[&write_second, &edit_first], &asks.refuse());
    assert!(seen.cards.is_empty(), "within-scope repeats must auto-allow: {:?}", seen.cards);
    assert_eq!(std::fs::read_to_string(proj.join("second.txt")).unwrap(), "beta\n");
    assert_eq!(std::fs::read_to_string(proj.join("first.txt")).unwrap(), "gamma\n");

    // 3) Another chat in the same project still asks.
    let write_third = format!("write_file {}", json!({"path": "third.txt", "content": "delta\n"}));
    let seen = asks.turn(db, &two, &[&write_third], &asks.refuse());
    assert_eq!(seen.cards.len(), 1, "grant must not leak to another chat");
    assert!(!proj.join("third.txt").exists());

    // A folder grant can never broaden the workspace. The file tool rejects both paths
    // before any approval, so no card can authorise them.
    let expected_key = scoped_allow_key(eva_worklevel::WorkLevel::Balanced, Mode::Changes, &sample_grant);
    assert!(db.has_chat_session_allow("eva", &one, &expected_key));
    let other_abs = other_dir.join("outside.txt").display().to_string();
    let outside = [
        format!("write_file {}", json!({"path": "../other-project/rel.txt", "content": "nope"})),
        format!("write_file {}", json!({"path": other_abs, "content": "nope"})),
    ];
    let chat = asks.another(&one);
    db.add_chat_session_allow("eva", &chat, &expected_key, &expected_label).unwrap();
    let seen = asks.turn(db, &chat, &[&outside[0], &outside[1]], &asks.refuse());
    assert!(seen.cards.is_empty());
    let errors: Vec<_> = seen.sent.iter()
        .filter_map(|s| s["messages"].as_array()?.last())
        .filter(|r| r["role"] == "tool")
        .filter_map(|r| r["content"].as_str())
        .collect();
    assert_eq!(errors.len(), 2);
    assert!(errors.iter().all(|e| e.starts_with("workspace error:") && e.contains("workspace")));

    // Links, secrets and settings still ask each time and never offer a repeat approval.
    let blocked_calls = [
        format!("write_file {}", json!({"path": "escape.txt", "content": "nope"})),
        format!("write_file {}", json!({"path": ".env", "content": "DEMO=1\n"})),
        format!("write_file {}", json!({"path": ".git/config", "content": "[core]\n"})),
        format!("write_file {}", json!({"path": ".bashrc", "content": "echo hi\n"})),
        format!("write_file {}", json!({"path": ".github/workflows/ci.yml", "content": "name: ci\n"})),
        format!("write_file {}", json!({"path": "leak.txt", "content": synthetic_secret})),
    ];
    for pair in blocked_calls.chunks(2) {
        let chat = asks.another(&one);
        db.add_chat_session_allow("eva", &chat, &expected_key, &expected_label).unwrap();
        let refs: Vec<&str> = pair.iter().map(String::as_str).collect();
        let seen = asks.turn(db, &chat, &refs, &asks.refuse());
        assert_eq!(seen.cards.len(), pair.len(), "must ask for {pair:?}: {:?}", seen.cards);
        for card in &seen.cards {
            assert!(
                card.get("session_allow_key").is_none(),
                "must never offer session grant for {pair:?}: {card}"
            );
        }
    }
    assert!(!other_dir.join("rel.txt").exists());
    assert!(!other_dir.join("outside.txt").exists());
    assert!(!other_dir.join("escaped.txt").exists());
    assert!(!proj.join("leak.txt").exists());

    // 5) Refused commands are still refused with zero cards even while a scoped grant is active.
    let seen = asks.turn(db, &one, &["echo hi > made.txt; false && rm -rf ~"], &asks.refuse());
    assert!(seen.cards.is_empty() && !seen.ran, "Refused must never be overridden by a grant");

    // 6) Preserved independent explicit allowances stay intact while scoped grants clear on ask_again.
    assert!(db.has_chat_session_allow("eva", &one, "web"));
    assert!(db.has_chat_session_allow("eva", &one, "plugin:demo:list_items"));
    let _ = db.ask_again(&Scope::chat("eva", &one));
    assert!(db.has_chat_session_allow("eva", &one, "web"), "independent web allow must stay");
    assert!(db.has_chat_session_allow("eva", &one, "plugin:demo:list_items"), "independent plugin allow must stay");
    let seen = asks.turn(db, &one, &[&write_third], &asks.refuse());
    assert_eq!(seen.cards.len(), 1, "ask_again must clear scoped grant");
}

#[cfg(unix)]
#[test]
fn scoped_grants_clear_on_mode_level_reset_and_reject_stale_pending_cards() {
    let asks = Asks::new();
    let (db, one) = (&asks.f.db, asks.chat());
    let scope = Scope::chat("eva", &one);
    let write = |name: &str| format!("write_file {}", json!({"path": name, "content": "ok\n"}));
    let approve_session = |cfg: &EvaConfig, id: &str| {
        let who = Decider { actor: "local-owner".into(), via: "test".into() };
        crate::approvals_exec::decide_with_session(cfg, db, id, true, None, &who, None, None, true).unwrap();
    };

    // 1) Grant in Changes mode, then drop WorkLevel to Safe and raise back to Balanced -> never revived.
    assert_eq!(asks.turn(db, &one, &[&write("w1.txt")], &approve_session).cards.len(), 1);
    assert!(asks.turn(db, &one, &[&write("w2.txt")], &asks.refuse()).cards.is_empty());
    eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Safe, eva_worklevel::SetFrom::Computer).unwrap();
    assert_eq!(asks.turn(db, &one, &[&write("w3.txt")], &asks.refuse()).cards.len(), 1);
    eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    assert_eq!(
        asks.turn(db, &one, &[&write("w3.txt")], &asks.refuse()).cards.len(),
        1,
        "raising WorkLevel back must not revive a cleared scoped grant"
    );

    // 2) Grant in Changes mode, switch mode to Strict and back to Changes -> never revived.
    let two = asks.another(&one);
    assert_eq!(asks.turn(db, &two, &[&write("m1.txt")], &approve_session).cards.len(), 1);
    let mut strict_db = db.clone();
    strict_db.project_access = Access::Strict;
    assert_eq!(asks.turn(&strict_db, &two, &[&write("m2.txt")], &asks.refuse()).cards.len(), 1);
    assert_eq!(
        asks.turn(db, &two, &[&write("m2.txt")], &asks.refuse()).cards.len(),
        1,
        "switching back to Changes must not revive cleared scoped grant"
    );

    // 3) Starting Allow everything clears scoped grants; turning it off does not revive them.
    let three = asks.another(&one);
    let scope3 = Scope::chat("eva", &three);
    assert_eq!(asks.turn(db, &three, &[&write("e1.txt")], &approve_session).cards.len(), 1);
    db.stop_asking(&scope3, "local-owner", Default::default()).unwrap();
    assert!(db.ask_again(&scope3));
    assert_eq!(asks.turn(db, &three, &[&write("e2.txt")], &asks.refuse()).cards.len(), 1);

    // 4) Stale pending approval: mode changes while card waits -> approving with allow_session: true
    //    allows the single step but MUST NOT persist the stale scoped grant.
    let four = asks.another(&one);
    let scope4 = Scope::chat("eva", &four);
    let stale_recorded = std::cell::RefCell::new(false);
    let seen = asks.turn(db, &four, &[&write("s1.txt")], &|cfg, id| {
        db.chosen_access.choose(&scope4, Access::Strict);
        let who = Decider { actor: "local-owner".into(), via: "test".into() };
        let (_, rec) = crate::approvals_exec::decide_with_session(cfg, db, id, true, None, &who, None, None, true).unwrap();
        *stale_recorded.borrow_mut() = rec.is_some();
    });
    assert_eq!(seen.cards.len(), 1);
    assert!(!*stale_recorded.borrow(), "stale card after mid-turn mode change must not record a scoped grant");
    assert!(db.list_chat_session_allows("eva", &four).unwrap().is_empty());

    // 5) Folder swap at same path invalidates earlier folder grant (inode mismatch).
    let five = asks.another(&one);
    assert_eq!(asks.turn(db, &five, &[&write("swap1.txt")], &approve_session).cards.len(), 1);
    let backup = asks.f.dir.join("project-old");
    std::fs::rename(&asks.f.project, &backup).unwrap();
    std::fs::create_dir_all(&asks.f.project).unwrap();
    assert_eq!(
        asks.turn(db, &five, &[&write("swap2.txt")], &asks.refuse()).cards.len(),
        1,
        "swapped folder at same path must not match earlier grant"
    );
    let _ = scope;
}

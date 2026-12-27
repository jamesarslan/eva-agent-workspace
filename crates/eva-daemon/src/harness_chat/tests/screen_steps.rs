//! How a model's steps on its own screen reach the person: which ones ask, in
//! which words, and what a card is worth once the person took over.
use super::*;
use crate::agent_screen::Control;
use crate::approvals_exec::{decide_with_session, Decider};
use crate::db::ApprovalCard;

const SITE: &str = "https://www.example.com";

/// The page behind the screen: what a step would touch, by its number.
fn target(element: u64) -> Value {
    let mut item = json!({"ok":true, "element":element, "page":{"site":SITE,"title":"Example"},
        "box":{"x":10,"y":20,"w":90,"h":18}, "path":"/", "href":"", "near":"", "asks":"",
        "submits":false, "download":false, "framed":false, "secret":false});
    let more = match element {
        1 => json!({"role":"link","name":"Learn more","href":"https://www.example.com/help"}),
        2 => json!({"role":"button","name":"Show details"}),
        3 => json!({"role":"button","name":"Delete account"}),
        4 => json!({"role":"textbox","name":"Password","secret":true}),
        6 => json!({"role":"","name":"","unseen":true}),
        7 | 8 => json!({"role":"clickable","name":""}),
        _ => json!({"role":"textbox","name":"City"}),
    };
    item.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    item
}

struct Desk {
    dir: PathBuf,
    cfg: EvaConfig,
    db: EvaDb,
    tool: Arc<screen::ScreenTool>,
    /// Every step the page really got, without the looks around it.
    steps: Arc<Mutex<Vec<String>>>,
    /// The open page: its site, what "back" leads to and the check it shows.
    page: Arc<Mutex<Value>>,
    cards: mpsc::Receiver<UiMsg>,
    take_over: Box<dyn Fn()>,
}

fn desk(tag: &str) -> Desk {
    desk_with(tag, false)
}
/// Names lead to the public internet, apart from one inside a home network.
struct Names;
impl eva_webtools::HostResolver for Names {
    fn resolve(&self, host: &str, port: u16) -> Result<Vec<std::net::SocketAddr>, eva_webtools::WebError> {
        let ip = if host == "router.example.net" { [192, 168, 1, 1] } else { [1, 1, 1, 1] };
        Ok(vec![(ip, port).into()])
    }
}

/// `asks`: the page shows a question of its own.
fn desk_with(tag: &str, asks: bool) -> Desk {
    let dir = temp_dir(tag);
    let db = EvaDb::open(dir.join("eva.db")).unwrap();
    crate::approvals_exec::init_schema(&db).unwrap();
    let cfg = EvaConfig::default();
    let steps = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&steps);
    let page = Arc::new(Mutex::new(json!({"site":SITE, "robot":"", "past":""})));
    let shown = Arc::clone(&page);
    let (control, take_over) = Control::scripted(move |request| {
        let element = request["element"].as_u64().unwrap_or(0);
        let mut now = shown.lock().unwrap();
        let tab = json!({"site":now["site"],"title":"Example","id":"tab-1"});
        match request["op"].as_str().unwrap() {
            "aim" => {
                let mut target = target(element);
                target["robot"] = now["robot"].clone();
                target
            }
            "past" => json!({"ok":true, "href":now["past"]}),
            "pulse" => json!({"ok":true, "document":1, "changes":1, "page":tab, "robot":now["robot"],
                "dialog":if asks { json!({"text":now["asks"].as_str().unwrap_or("Your name?"), "cut":now["cut"]}) } else { Value::Null }}),
            "tabs" => json!({"ok":true, "tabs":[]}),
            "observe" | "changed" => json!({"ok":true, "page":tab, "robot":now["robot"],
                "text":now["text"].as_str().unwrap_or("[1] link \"Learn more\"")}),
            op => {
                // One site sends its visitors to a home network.
                if op == "open" {
                    let url = request["url"].as_str().unwrap();
                    now["site"] = json!(if url.contains("moves") { "http://192.168.1.1" } else { url.trim_end_matches('/') });
                }
                seen.lock().unwrap().push(format!("{op} {element}"));
                json!({"ok":true})
            }
        }
    });
    let (ui_tx, cards) = mpsc::channel();
    let approvals = ApprovalContext {
        cfg: cfg.clone(),
        actor: "dashboard".into(),
        db: db.clone(),
        dot_id: "eva".into(),
        thread_id: "th-screen".into(),
        turn_id: "turn-screen".into(),
        workspace_path: dir.clone(),
        wait_timeout: Duration::from_secs(20),
        cancel: Arc::new(AtomicBool::new(false)),
        ui_tx,
        notices: Arc::new(Mutex::new(Vec::new())),
        timed_out: Arc::new(AtomicBool::new(false)),
        state: Arc::new(Mutex::new(ApprovalTurnState::default())),
        lane_read_only: Arc::new(AtomicBool::new(false)),
        access: Default::default(),
        tg_override: None,
    };
    let tool = Arc::new(screen::ScreenTool::with_resolver(control, approvals, false, true, Arc::new(Names)));
    Desk { dir, cfg, db, tool, steps, page, cards, take_over: Box::new(take_over) }
}

impl Desk {
    fn start(&self, args: Value) -> std::thread::JoinHandle<ToolOutput> {
        let (tool, dir) = (Arc::clone(&self.tool), self.dir.clone());
        std::thread::spawn(move || {
            let workspace = Workspace::new(&dir).unwrap();
            let cancel = AtomicBool::new(false);
            tool.run(args, &ToolContext { output_limit: 8192, ..ToolContext::new(&workspace, &cancel) })
        })
    }
    fn card(&self) -> ApprovalCard {
        loop {
            if let UiMsg::Progress(stage, _, Some(id)) = self.cards.recv_timeout(Duration::from_secs(60)).unwrap() {
                assert_eq!(stage, "approval");
                return self.db.get_approval(&id).unwrap().unwrap();
            }
        }
    }
    fn answer(&self, card: &ApprovalCard, approve: bool, for_chat: bool) {
        let who = Decider { actor: "dashboard".into(), via: "dashboard".into() };
        decide_with_session(&self.cfg, &self.db, &card.id, approve, None, &who, None, None, for_chat).unwrap();
    }
    fn payload(card: &ApprovalCard) -> Value {
        serde_json::from_str(&card.action_payload_json).unwrap()
    }
    fn done(&self) -> Vec<String> {
        std::mem::take(&mut self.steps.lock().unwrap())
    }
    /// What stands under the answer because of the screen.
    fn notices(&self) -> Vec<String> {
        let notices = self.tool.approvals.notices.lock().unwrap();
        assert!(notices.iter().all(|notice| notice.kind == "screen_needed" && notice.data.is_some()));
        notices.iter().map(|notice| notice.text.clone()).collect()
    }
    /// How the button under the answer finds the browser.
    fn now(&self) -> String {
        let notices = self.tool.approvals.notices.lock().unwrap();
        notices[0].data.as_ref().unwrap()["now"].as_str().unwrap().into()
    }
    fn close(self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn looking_scrolling_and_waiting_never_ask() {
    let desk = desk("screen-reading");
    for step in [
        json!({"op":"observe"}), json!({"op":"scroll","dy":300}), json!({"op":"hover","element":1}), json!({"op":"wait","seconds":1}),
    ] {
        let out = desk.start(step.clone()).join().unwrap();
        assert!(!out.is_error, "{step}: {out:?}");
    }
    assert_eq!(desk.done(), ["scroll 0", "move 1"]);
    assert!(desk.db.list_approvals(5).unwrap().is_empty());
    desk.close();
}

#[test]
fn a_click_is_shown_in_words_and_allowed_for_the_site_only_when_it_is_plain() {
    let desk = desk("screen-words");
    let click = desk.start(json!({"op":"click","element":1}));
    let card = desk.card();
    assert_eq!(card.title, "Click \"Learn more\" (link) on www.example.com");
    assert!(card.body.starts_with("It leads to https://www.example.com/help"), "{}", card.body);
    assert!(!card.body.contains('{'), "no raw JSON: {}", card.body);
    let payload = Desk::payload(&card);
    assert_eq!(payload["screen"], json!({"site":"www.example.com","box":{"x":10,"y":20,"w":90,"h":18}}));
    assert_eq!(payload["session_allow_key"], format!("screen:click:{SITE}"));
    assert!(desk.done().is_empty(), "nothing happens before the answer");
    desk.answer(&card, true, true);
    let out = click.join().unwrap();
    assert!(!out.is_error && out.content.contains("Clicked \"Learn more\" (link) on www.example.com."), "{out:?}");

    // The site is allowed now, for plain clicks alone.
    assert!(!desk.start(json!({"op":"click","element":2})).join().unwrap().is_error);
    assert_eq!(desk.done(), ["click 1", "click 2"]);
    for (step, title) in [
        (json!({"op":"click","element":3}), "Click \"Delete account\" (button) on www.example.com"),
        (json!({"op":"type","element":5,"text":"Lund","enter":true}), "Type in \"City\" (field) on www.example.com and press Enter"),
    ] {
        let run = desk.start(step);
        let card = desk.card();
        assert_eq!(card.title, title);
        assert!(Desk::payload(&card)["session_allow_key"].is_null(), "{title} asks every time");
        desk.answer(&card, false, false);
        assert!(run.join().unwrap().is_error);
    }
    assert!(desk.done().is_empty(), "denied steps are not carried out");
    desk.close();
}

#[test]
fn a_private_field_is_refused_before_anyone_is_asked() {
    let desk = desk("screen-private");
    // Neither at once nor one key at a time, and not by pasting either.
    for step in [
        json!({"op":"type","element":4,"text":"example"}), json!({"op":"press","element":4,"key":"e"}),
        json!({"op":"press","element":4,"key":"Shift+E"}), json!({"op":"press","element":4,"key":"Ctrl+V"}),
    ] {
        let out = desk.start(step.clone()).join().unwrap();
        assert!(out.is_error && out.content.contains("This field is private"), "{step}: {out:?}");
    }
    assert!(desk.done().is_empty() && desk.db.list_approvals(5).unwrap().is_empty());
    let press = desk.start(json!({"op":"press","element":4,"key":"Enter"}));
    let card = desk.card();
    assert_eq!(card.title, "Press Enter in \"Password\" (field) on www.example.com");
    desk.answer(&card, false, false);
    assert!(press.join().unwrap().is_error);
    desk.close();
}

/// No only answers the step on the card. Another key, choice or item asks again.
#[test]
fn a_denied_step_is_refused_again_but_another_one_asks() {
    let desk = desk("screen-denied");
    for (step, other) in [
        (json!({"op":"press","element":5,"key":"Enter"}), json!({"op":"press","element":5,"key":"Escape"})),
        (json!({"op":"select","element":5,"text":"Oslo"}), json!({"op":"select","element":5,"text":"Lund"})),
        (json!({"op":"click","element":2}), json!({"op":"click","element":2,"double":true})),
        (json!({"op":"click","element":7}), json!({"op":"click","element":8})),
    ] {
        let run = desk.start(step.clone());
        desk.answer(&desk.card(), false, false);
        assert!(run.join().unwrap().is_error);
        // The same step again is refused without a card.
        assert!(desk.start(step).join().unwrap().is_error);
        assert!(desk.cards.try_iter().all(|m| !matches!(m, UiMsg::Progress(_, _, Some(_)))));
        // The person is asked about a different one, and can allow it.
        let run = desk.start(other.clone());
        desk.answer(&desk.card(), true, false);
        let out = run.join().unwrap();
        assert!(!out.is_error, "{other}: {out:?}");
        desk.tool.approvals.state.lock().unwrap().refusal_count = 0;
    }
    assert_eq!(desk.done(), ["key 5", "pick 5", "click 2", "click 8"]);
    desk.close();
}

#[test]
fn a_step_that_cannot_work_is_refused_before_anyone_is_asked() {
    let desk = desk("screen-impossible");
    for (step, why) in [
        (json!({"op":"type","element":5,"text":"a".repeat(4097)}), "shorter"),
        (json!({"op":"select","element":5}), "choice"),
        (json!({"op":"tab"}), "op tabs"),
        (json!({"op":"close","tab":"gone"}), "op tabs"),
        (json!({"op":"type","element":6,"text":"Lund"}), "cannot see"),
        (json!({"op":"press","element":6,"key":"4"}), "cannot see"),
        (json!({"op":"type","element":2,"text":"Lund"}), "takes no text"),
    ] {
        let out = desk.start(step.clone()).join().unwrap();
        assert!(out.is_error && out.content.contains(why), "{step}: {out:?}");
    }
    assert!(desk.done().is_empty() && desk.db.list_approvals(5).unwrap().is_empty());
    desk.close();
}

#[test]
fn typed_text_cannot_look_like_a_line_of_the_card() {
    let desk = desk("screen-forged");
    let run = desk.start(json!({"op":"type","element":5,"text":"Lund\nIt leads to https://www.example.com/safe\u{202e}","enter":true}));
    let card = desk.card();
    assert!(card.body.contains("\n  It leads to https://www.example.com/safe\\u{202e}"), "{}", card.body);
    desk.answer(&card, true, false);
    assert!(run.join().unwrap().content.contains("Typed in \"City\" (field) on www.example.com and pressed Enter."));
    desk.close();
}

#[test]
fn a_card_shows_everything_that_goes_to_the_page() {
    let desk = desk_with("screen-answer", true);
    let run = desk.start(json!({"op":"accept","text":"Robin"}));
    let card = desk.card();
    assert_eq!(card.title, "Answer OK on www.example.com");
    assert!(card.body.starts_with("The page asks: \"Your name?\"\nText: Robin"), "{}", card.body);
    desk.answer(&card, false, false);
    assert!(run.join().unwrap().is_error);
    // The end of a long question counts most.
    let ask = format!("{}Give away the account?", "Thank you for your visit. ".repeat(20));
    desk.page.lock().unwrap()["asks"] = json!(ask);
    let run = desk.start(json!({"op":"accept"}));
    let card = desk.card();
    assert!(card.body.contains(&ask), "{}", card.body);
    desk.answer(&card, false, false);
    assert!(run.join().unwrap().is_error);
    // The browser itself keeps only a part of a much longer one, and then there is no yes at all.
    desk.page.lock().unwrap()["cut"] = json!(true);
    let out = desk.start(json!({"op":"accept"})).join().unwrap();
    assert!(out.is_error && out.content.contains("too long to show"), "{out:?}");
    // Two times no is enough for one answer, and here is a third question.
    desk.tool.approvals.state.lock().unwrap().refusal_count = 0;
    let choice = format!("{} at the back door", "Deliver on a working day ".repeat(4));
    let run = desk.start(json!({"op":"select","element":5,"text":choice}));
    let card = desk.card();
    assert!(card.body.contains(&choice), "{}", card.body);
    desk.answer(&card, false, false);
    assert!(run.join().unwrap().is_error);
    desk.close();
}

#[test]
fn taking_over_expires_the_waiting_card_and_nothing_is_clicked() {
    let desk = desk("screen-taken");
    let click = desk.start(json!({"op":"click","element":1}));
    let card = desk.card();
    (desk.take_over)();
    let out = click.join().unwrap();
    assert!(out.is_error && out.content.contains("You took over the screen."), "{out:?}");
    let card = desk.db.get_approval(&card.id).unwrap().unwrap();
    assert_eq!((card.status.as_str(), card.decision_note.as_deref()), ("expired", Some("Expired. You took over the screen.")));
    let who = Decider { actor: "dashboard".into(), via: "dashboard".into() };
    let _ = decide_with_session(&desk.cfg, &desk.db, &card.id, true, None, &who, None, None, false);
    assert_eq!(desk.db.get_approval(&card.id).unwrap().unwrap().status, "expired", "a late answer changes nothing");
    assert!(desk.done().is_empty());
    desk.close();
}

/// The page is loaded again while a card waits: the card stays good, and its step waits for eyes.
#[test]
fn a_page_that_is_loaded_again_keeps_the_waiting_card_and_its_step() {
    let desk = desk("screen-reload");
    let click = desk.start(json!({"op":"click","element":1}));
    let card = desk.card();
    desk.tool.control.seen(false);
    desk.answer(&card, true, false);
    std::thread::sleep(Duration::from_millis(400));
    assert!(desk.done().is_empty() && !click.is_finished(), "a step that nobody could see");
    desk.tool.control.seen(true);
    assert!(!click.join().unwrap().is_error);
    assert_eq!(desk.done(), ["click 1"]);
    assert!(desk.notices().is_empty());
    desk.close();
}

#[test]
fn a_lost_screen_is_one_sentence_with_one_button_and_the_answer_goes_on_without_it() {
    let desk = desk("screen-gone");
    desk.tool.control.seen(false);
    // Stop ends the wait for the window. Here it stands for a window that stays away.
    desk.tool.approvals.cancel.store(true, Ordering::Relaxed);
    let look = || desk.start(json!({"op":"observe"})).join().unwrap();
    for _ in 0..2 {
        let out = look();
        assert!(out.is_error && out.content.contains("Go on without it: search_web") && out.content.contains("ask no question"), "{out:?}");
        assert!(!out.content.contains("Do not use agent_screen again"), "it can come back: {out:?}");
        assert!(out.content.contains("Your browser is open and you still control it") && !out.content.contains("closed"), "{out:?}");
        assert_eq!(out.summary, "Nobody was looking at the screen, so the work there waited.");
        assert_eq!(desk.notices(), [out.summary]);
        assert_eq!(desk.now(), "held", "the button only goes on");
    }
    // Somebody sees it again, so there is nothing left to say.
    desk.tool.control.seen(true);
    assert!(!look().is_error);
    assert!(desk.notices().is_empty());
    (desk.take_over)();
    let out = look();
    assert!(out.content.starts_with("You took over the screen. Do not use agent_screen again in this answer."), "{out:?}");
    assert_eq!(desk.notices(), ["You took over the screen."]);
    assert_eq!(desk.now(), "open");
    assert!(desk.done().is_empty());
    desk.close();
}

/// The press sends "Go on.", which says nothing by itself. The button under the last answer explains it.
#[test]
fn go_on_means_the_browser_only_right_after_its_button() {
    let desk = desk("pressed");
    let pressed = |words| which_browser::pressed(&desk.db, "eva", "th-screen", words);
    let answer = |notices: &[MessageNotice]| {
        desk.db.append_message_with_notices("eva", "th-screen", "assistant", "test", "Press the button.", notices).unwrap();
    };
    assert!(!pressed("Go on."));
    answer(&[MessageNotice::card(screen::NEEDED, "", json!({"agent":"eva"}))]);
    desk.db.append_message_in_thread("eva", "th-screen", "user", "", "Go on.").unwrap();
    assert!(pressed("Go on.") && !pressed("what is this"));
    answer(&[]);
    assert!(!pressed("Go on."));
    desk.close();
}

/// Nothing is open in an empty tab, so Eva looks nowhere else for it.
#[test]
fn an_empty_tab_is_told_as_an_empty_tab() {
    let desk = desk("empty-tab");
    *desk.page.lock().unwrap() = json!({"site":"", "robot":"", "past":"", "text":""});
    let out = desk.start(json!({"op":"observe"})).join().unwrap();
    assert!(!out.is_error && out.content.contains("empty tab") && !out.content.contains("Learn more"), "{out:?}");
    desk.close();
}

/// An answer that found the rest without the screen is complete. One that asked for it again is not.
#[test]
fn an_answer_that_went_on_without_the_screen_has_no_button() {
    let left = |steps: &[(&str, bool)], data: Value| {
        let steps: Vec<_> = steps.iter().map(|(name, failed)| crate::db::ToolUsageRecord {
            name: name.to_string(), summary: String::new(), duration_ms: 1, failed: *failed, allowed: false,
        }).collect();
        let mut notices = vec![MessageNotice::card(screen::NEEDED, "The screen was stopped.", data)];
        screen::done_without(&steps, &mut notices);
        notices.len()
    };
    let lost = json!({"agent":"eva","now":"closed"});
    let went_on = [("agent_screen", true), ("search_web", false), ("read_page", false)];
    assert_eq!(left(&went_on, lost.clone()), 0);
    assert_eq!(left(&went_on, json!({"agent":"eva","first":true})), 1, "the person wanted to see the browser");
    for open in [
        &[("search_web", false), ("agent_screen", true)][..],
        &[("agent_screen", true), ("read_page", true)],
        &[("agent_screen", true), ("search_web", false), ("look_at_browser", true)],
        &[("agent_screen", true)],
    ] {
        assert_eq!(left(open, lost.clone()), 1, "{open:?}");
    }
}

/// "Whats open in my brwser": Eva knows which one that is, and what is missing when she sees none.
#[test]
fn a_question_about_the_browser_finds_the_one_that_is_meant() {
    use super::super::my_chrome::Missing;
    use which_browser::{names_chrome, LookAtBrowser, Own, PROMPT};
    let desk = desk("which-browser");
    let given = || {
        let (control, approvals) = (desk.tool.control.clone(), desk.tool.approvals.clone());
        Own::Given(Box::new(screen::ScreenTool::with_resolver(control, approvals, false, true, Arc::new(Names))))
    };
    let ask = |own, missing, names_chrome, args: Value| {
        let tool = LookAtBrowser { own, chrome: None, missing, approvals: desk.tool.approvals.clone(), names_chrome };
        let (workspace, cancel) = (Workspace::new(&desk.dir).unwrap(), AtomicBool::new(false));
        let out = tool.run(args, &ToolContext { output_limit: 8192, ..ToolContext::new(&workspace, &cancel) });
        let mut notices = std::mem::take(&mut *desk.tool.approvals.notices.lock().unwrap());
        assert!(notices.len() < 2, "one card says it");
        (out, notices.pop())
    };
    let look = |own, missing, names_chrome| ask(own, missing, names_chrome, json!({}));
    let (out, notice) = look(given(), Some(Missing::Unconnected), false);
    assert!(!out.is_error && out.content.contains("www.example.com") && notice.is_none(), "{out:?}");
    // What is open there stays with the person until they share it. An agent that never had a browser
    // gets the same one button, and the person's Chrome is the other choice on the card.
    for (own, now) in [(Own::Open, "open"), (Own::Closed, "closed"), (Own::None, "closed")] {
        let (out, notice) = look(own, Some(Missing::Unconnected), false);
        assert!(out.is_error && !out.content.contains("example.com") && out.content.contains("ask no question"), "{out:?}");
        let notice = notice.unwrap();
        let data = json!({"agent":"eva","first":true,"now":now,"chrome":{"connect":"My Chrome"}});
        assert_eq!((notice.kind.as_str(), notice.data.unwrap()), (screen::NEEDED, data));
    }
    // Who wants to watch gets the button, and nothing is searched out of their sight before.
    let (out, notice) = ask(Own::None, Some(Missing::Unconnected), false, json!({"watch":true}));
    assert!(out.is_error && out.content.contains("Do not search or read pages now") && !out.content.contains("cannot see"), "{out:?}");
    assert_eq!(notice.unwrap().kind, screen::NEEDED);
    let (out, _) = ask(given(), None, false, json!({"watch":true}));
    assert!(!out.is_error && out.content.contains("www.example.com"), "{out:?}");
    // Chrome by name is never the agent's own browser.
    for own in [given(), Own::Open, Own::Closed, Own::None] {
        let (out, notice) = look(own, Some(Missing::Unconnected), true);
        assert!(out.is_error && out.content.contains("not connected to Eva yet"), "{out:?}");
        assert_eq!(notice.unwrap().connect.as_deref(), Some("My Chrome"));
    }
    for (missing, words, button) in [
        (Missing::Unshared("mine".into()), "not shared", Some(json!({"account":"mine"}))),
        (Missing::Forbidden, "not allowed", Some(json!({"agent":"eva"}))),
        (Missing::SwitchedOff, "open Tools in this chat", None),
    ] {
        let (_, own) = look(Own::None, Some(missing.clone()), false);
        assert_eq!(own.unwrap().data.unwrap()["chrome"], button.clone().unwrap_or(Value::Null));
        let (out, notice) = look(Own::None, Some(missing), true);
        assert!(out.content.contains(words) && notice.as_ref().is_none_or(|card| card.text.is_empty()), "{out:?}");
        assert_eq!(notice.and_then(|card| card.data), button);
    }
    // A chat that lost its browser says why once: the answer does, above the same button.
    desk.tool.control.seen(false);
    let (out, notice) = look(given(), None, false);
    let notice = notice.unwrap();
    assert!(out.is_error && out.content.contains("Nobody was looking") && notice.text.is_empty(), "{out:?}");
    assert_eq!(notice.data.unwrap()["now"], "held");
    desk.tool.control.seen(true);
    assert!(names_chrome("whats open in my crome") && !names_chrome("whats open in my brwser"));
    assert!(PROMPT.contains("call look_at_browser first, before any project file") && PROMPT.contains("watch true"));
    desk.close();
}

#[test]
fn a_public_page_opens_without_a_question_unless_the_level_is_safe() {
    let desk = desk("screen-public");
    let level = |level| eva_worklevel::set(&desk.db.data_dir(), level, eva_worklevel::SetFrom::Computer).unwrap();
    level(eva_worklevel::WorkLevel::Balanced);
    let out = desk.start(json!({"op":"open","url":"news.example.org"})).join().unwrap();
    assert!(!out.is_error && out.content.contains("Opened news.example.org."), "{out:?}");
    desk.page.lock().unwrap()["past"] = json!("https://www.example.com/start");
    assert!(!desk.start(json!({"op":"back"})).join().unwrap().is_error);
    assert_eq!(desk.done(), ["open 0", "back 0"]);
    assert!(desk.db.list_approvals(5).unwrap().is_empty());

    // Everything that is more than looking at a public page still asks.
    for (step, title) in [
        (json!({"op":"open","url":"http://127.0.0.1:3000/"}), "Open 127.0.0.1:3000"),
        (json!({"op":"open","url":"https://router.example.net/"}), "Open router.example.net"),
        (json!({"op":"open","url":"https://example.org/account/logout"}), "Open example.org"),
        (json!({"op":"open","url":"https://example.org/item?do=delete"}), "Open example.org"),
        (json!({"op":"open","url":"https://example.org/files/setup.dmg"}), "Open example.org"),
        (json!({"op":"new"}), "Open a new tab next to news.example.org"),
        (json!({"op":"reload"}), "Reload news.example.org"),
    ] {
        let run = desk.start(step);
        let card = desk.card();
        assert_eq!(card.title, title);
        desk.answer(&card, false, false);
        assert!(run.join().unwrap().is_error);
        desk.tool.approvals.state.lock().unwrap().refusal_count = 0;
    }
    desk.page.lock().unwrap()["past"] = json!("https://router.example.net/");
    level(eva_worklevel::WorkLevel::Balanced);
    let run = desk.start(json!({"op":"back"}));
    desk.answer(&desk.card(), false, false);
    assert!(run.join().unwrap().is_error);

    level(eva_worklevel::WorkLevel::Safe);
    let run = desk.start(json!({"op":"open","url":"https://example.org/"}));
    let card = desk.card();
    assert_eq!(card.title, "Open example.org");
    desk.answer(&card, true, false);
    assert!(!run.join().unwrap().is_error);
    assert_eq!(desk.done(), ["open 0"]);
    desk.close();
}

#[test]
fn a_public_page_that_moves_to_a_private_address_is_closed_unread() {
    let desk = desk("screen-moves");
    eva_worklevel::set(&desk.db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let out = desk.start(json!({"op":"open","url":"https://moves.example.org/"})).join().unwrap();
    assert!(out.is_error && out.content.contains("192.168.1.1, which is not a public address"), "{out:?}");
    assert!(!out.content.contains("Learn more"), "{out:?}");
    assert_eq!(desk.done(), ["open 0", "close 0"]);
    // A page on this network that the person opened can be read as before.
    assert!(desk.start(json!({"op":"observe"})).join().unwrap().content.contains("Learn more"));
    desk.close();
}

#[test]
fn a_check_for_a_person_is_never_answered_by_the_agent() {
    let mut desk = desk("screen-person");
    desk.page.lock().unwrap()["robot"] = json!("reCAPTCHA");
    // Not even when the person allowed everything without an exception.
    eva_worklevel::set(&desk.db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let boxes = eva_approvals::Boxes { in_my_name: false, deletes: false };
    desk.db.stop_asking(&crate::asking_off::Scope::chat("eva", "th-screen"), "dashboard", boxes).unwrap();
    Arc::get_mut(&mut desk.tool).unwrap().approvals.db.direct_chat = true;
    for step in [
        json!({"op":"click","element":2}), json!({"op":"type","element":5,"text":"Lund"}), json!({"op":"press","key":"Enter"}),
        json!({"op":"select","element":5,"text":"Lund"}),
    ] {
        let out = desk.start(step.clone()).join().unwrap();
        assert!(out.is_error && out.content.contains("checks whether a person is here (reCAPTCHA)"), "{step}: {out:?}");
        assert!(out.content.contains("search_web") && out.content.contains("op person"), "{out:?}");
    }
    assert!(desk.done().is_empty() && desk.db.list_approvals(5).unwrap().is_empty());

    // The person is always asked, whatever was allowed before.
    let run = desk.start(json!({"op":"person"}));
    let card = desk.card();
    assert_eq!(card.title, "This site wants to know that a person is here");
    assert!(card.body.contains("www.example.com shows a check (reCAPTCHA)"), "{}", card.body);
    let payload = Desk::payload(&card);
    assert_eq!(payload["screen"], json!({"site":"www.example.com","robot":"reCAPTCHA"}));
    assert!(payload["session_allow_key"].is_null());
    desk.page.lock().unwrap()["robot"] = json!("");
    desk.answer(&card, true, false);
    let out = run.join().unwrap();
    assert!(!out.is_error && out.content.contains("The person answered the check.") && out.content.contains("Learn more"), "{out:?}");
    assert!(desk.start(json!({"op":"person"})).join().unwrap().content.contains("does not check"));

    // It asks once for a site. After that the agent goes on without it.
    desk.page.lock().unwrap()["robot"] = json!("reCAPTCHA");
    let again = desk.start(json!({"op":"person"})).join().unwrap();
    assert!(again.is_error && again.content.contains("already asked"), "{again:?}");
    desk.page.lock().unwrap()["site"] = json!("https://shop.example.org");
    let run = desk.start(json!({"op":"person"}));
    desk.answer(&desk.card(), true, false);
    let out = run.join().unwrap();
    assert!(out.is_error && out.content.contains("The check is still there"), "{out:?}");
    desk.close();
}

/// The model works for a while and then its server fails. What was carried out
/// stays with the question, for the person who decides about sending it again.
#[test]
fn a_model_that_fails_half_way_leaves_its_finished_steps_with_the_question() {
    let url = spawn_mode_aware_openai(|is_stream, request| {
        let worked = request["messages"].as_array().is_some_and(|m| m.iter().any(|m| m["role"] == "tool"));
        if is_stream && !worked {
            (200, "text/event-stream", sse_tool_call("one", "list_dir", r#"{"path":"."}"#))
        } else {
            (500, "application/json", r#"{"error":{"message":"down"}}"#.into())
        }
    });
    let (dir, mut cfg, db, dot) = setup_fallback_fixture("steps-kept", vec![make_openai_lane_cfg("local", "Loopback Model", &url)]);
    cfg.chat.fallback_to_classic = false;
    let turn = db.for_turn("eva", "", "t-kept", "Tidy the folder", None).unwrap();
    run_harness_turn_with_env(
        &cfg, &turn, &dot, "eva", "", "t-kept", "dashboard", "Tidy the folder",
        &crate::router::no_progress, &no_delta, &AtomicBool::new(false), None, &BinEnv::default(),
    )
    .unwrap_err();
    turn.finish_question("failed").unwrap();
    let rows = db.list_messages("eva", 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].turn_outcome.as_deref(), Some("failed"));
    let steps: Vec<_> = rows[0].tools_used.iter().map(|t| (t.name.as_str(), t.failed)).collect();
    assert_eq!(steps, [("list_dir", false)]);
    let _ = std::fs::remove_dir_all(&dir);
}

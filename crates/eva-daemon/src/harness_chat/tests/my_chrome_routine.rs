//! A routine that reads in the person's own Chrome: a synthetic Chrome behind the real rules.
use super::my_chrome::{call, http, server, share, store, Fixture};
use super::*;
use crate::agent_spaces::steps::{self, Kind, Status};
use crate::custom_routines::{self as routines, Browser, CustomRoutineRecord, RoutineClock, RoutineInput};
use crate::my_chrome::Tabs;
use chrono::{DateTime, FixedOffset, NaiveDate, SecondsFormat, Utc};
use eva_plugins::my_chrome::Problem;
use std::sync::atomic::AtomicUsize;

/// The person's own tab, which no routine and no model may hear about.
const PRIVATE: &str = "https://bank.example.com/account-1234";

#[derive(Default)]
struct Page {
    /// Where the address really leads.
    lands: &'static str,
    title: &'static str,
    children: Vec<Value>,
}

/// Tabs and pages like the ones the pinned server reports.
struct Chrome {
    tabs: Mutex<Vec<(u64, String)>>,
    next: AtomicUsize,
    pages: Mutex<BTreeMap<&'static str, Page>>,
    calls: Mutex<Vec<String>>,
}

impl Chrome {
    fn new() -> Arc<Self> {
        let words = |text: &str| json!({"role": "StaticText", "name": text});
        let inbox = Page {
            title: "Inbox",
            children: vec![
                words("Two new mails"),
                json!({"role": "textbox", "name": "Search", "value": "typed secret", "children": [words("typed secret")]}),
                json!({"role": "link", "name": "Invoice", "url": "https://mail.example.com/m/1"}),
            ],
            ..Page::default()
        };
        let sign_in = Page { title: "Welcome back", children: vec![json!({"role": "textbox", "name": "Password"})], ..Page::default() };
        let gone = Page { lands: "https://news.example.org/home", title: "Elsewhere", children: vec![words("another site")] };
        Arc::new(Self {
            tabs: Mutex::new(vec![(1, PRIVATE.into())]),
            next: AtomicUsize::new(2),
            pages: Mutex::new(BTreeMap::from([
                ("https://mail.example.com/", inbox),
                ("https://chat.example.com/", sign_in),
                ("https://moved.example.com/", gone),
            ])),
            calls: Mutex::default(),
        })
    }

    fn list(&self, open: Option<u64>) -> Value {
        let tabs = self.tabs.lock().unwrap();
        let rows: Vec<Value> = tabs.iter().map(|(id, url)| json!({"id": id, "url": url, "title": "Tab", "selected": Some(*id) == open})).collect();
        let lines: Vec<String> = tabs.iter().map(|(id, url)| format!("{id}: Tab ({url})")).collect();
        json!({"content": [{"type": "text", "text": format!("## Pages\n{}", lines.join("\n"))}], "structuredContent": {"pages": rows}})
    }

    fn answer(&self, tool: &str, arguments: &Value) -> Value {
        self.calls.lock().unwrap().push(tool.into());
        let id = arguments["pageId"].as_u64();
        match tool {
            "list_pages" => self.list(Some(1)),
            "new_page" => {
                assert_eq!((&arguments["url"], &arguments["background"]), (&json!("about:blank"), &json!(true)));
                let id = self.next.fetch_add(1, Ordering::SeqCst) as u64;
                self.tabs.lock().unwrap().push((id, "about:blank".into()));
                self.list(Some(id))
            }
            "navigate_page" => {
                let asked = arguments["url"].as_str().unwrap();
                let lands = self.pages.lock().unwrap().get(asked).map(|p| p.lands).filter(|l| !l.is_empty()).unwrap_or(asked).to_owned();
                for tab in self.tabs.lock().unwrap().iter_mut().filter(|tab| Some(tab.0) == id) {
                    tab.1.clone_from(&lands);
                }
                self.list(id)
            }
            "take_snapshot" => {
                let Some(url) = self.tabs.lock().unwrap().iter().find(|tab| Some(tab.0) == id).map(|tab| tab.1.clone()) else {
                    return json!({"isError": true, "content": [{"type": "text", "text": "No page found"}]});
                };
                let pages = self.pages.lock().unwrap();
                let page = pages.iter().find(|(asked, page)| **asked == url || page.lands == url).map(|(_, page)| page);
                let (title, children) = page.map_or(("", json!([])), |page| (page.title, json!(page.children)));
                json!({"content": [], "structuredContent": {"snapshot": {"role": "RootWebArea", "name": title, "url": url, "children": children}}})
            }
            "close_page" => {
                self.tabs.lock().unwrap().retain(|tab| Some(tab.0) != id);
                self.list(Some(1))
            }
            "select_page" => self.list(id),
            other => panic!("a routine must not call {other}"),
        }
    }

    fn tabs(&self) -> Vec<String> {
        self.tabs.lock().unwrap().iter().map(|tab| tab.1.clone()).collect()
    }
    fn called(&self, tool: &str) -> usize {
        self.calls.lock().unwrap().iter().filter(|call| *call == tool).count()
    }
}

/// UTC, at the time a test sets.
struct Clock(Mutex<DateTime<Utc>>);
impl Clock {
    fn at(&self, time: &str) -> String {
        let at = format!("2026-12-04T{time}:00.000Z");
        *self.0.lock().unwrap() = DateTime::parse_from_rfc3339(&at).unwrap().to_utc();
        at
    }
}
impl RoutineClock for Clock {
    fn now_utc(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
    fn now_local(&self) -> DateTime<FixedOffset> {
        self.now_utc().fixed_offset()
    }
    fn resolve_local(&self, date: NaiveDate, hour: u32, minute: u32) -> DateTime<FixedOffset> {
        date.and_hms_opt(hour, minute, 0).unwrap().and_utc().fixed_offset()
    }
    fn local(&self, at: DateTime<Utc>) -> DateTime<FixedOffset> {
        at.fixed_offset()
    }
    fn timezone_name(&self) -> String {
        "UTC".into()
    }
}

struct Home {
    dir: tempfile::TempDir,
    db: EvaDb,
    chrome: Arc<Chrome>,
    account: String,
    loader: Arc<dyn PluginLoader>,
    state: super::my_chrome::State,
    made: Arc<AtomicUsize>,
    clock: Clock,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Home {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn input(sites: &[&str]) -> RoutineInput {
    let raw = json!({"name": "Brief", "prompt": "Read my mail.", "agent": "eva", "schedule": {"kind": "daily", "time": "07:00"},
        "sites": sites, "browser": "my_chrome", "chosen_here": true});
    serde_json::from_value(raw).unwrap()
}

impl Home {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        crate::routines::init_schema(&db).unwrap();
        crate::approvals_exec::init_schema(&db).unwrap();
        let chrome = Chrome::new();
        let answers = Arc::clone(&chrome);
        let (url, server) = server(Arc::new(move |tool, arguments| answers.answer(tool, arguments))).await;
        let account = share(dir.path());
        let (state, made) = (super::my_chrome::running(), Arc::<AtomicUsize>::default());
        let loader = Arc::new(Fixture {
            inner: StorePluginLoader::new(store(dir.path()), Box::new(PathLookup)),
            server: http(&url),
            state: Arc::clone(&state),
            made: Arc::clone(&made),
        });
        let clock = Clock(Mutex::new(Utc::now()));
        clock.at("05:00");
        Self { dir, db, chrome, account, loader, state, made, clock, server }
    }

    fn routine(&self, sites: &[&str]) -> CustomRoutineRecord {
        let input = RoutineInput { chosen_here: true, ..input(sites) };
        let checked = routines::validate_input(&self.db, &input, Some(self.loader.as_ref())).unwrap();
        let id = routines::create_routine(&self.db, checked, &self.clock).unwrap().id;
        self.saved(&id)
    }
    fn saved(&self, id: &str) -> CustomRoutineRecord {
        routines::get_record(&self.db, id).unwrap().unwrap()
    }
    /// The person presses Connect and chooses Allow.
    async fn connect(&self) {
        let (db, loader) = (self.db.clone(), Arc::clone(&self.loader));
        tokio::task::spawn_blocking(move || db.chrome.connect(&loader).map(|_| ()).unwrap()).await.unwrap();
    }
    fn waits(&self, id: &str) -> String {
        let rec = self.saved(id);
        steps::settle_chrome(&self.db, Some(self.loader.as_ref()), &rec);
        routines::build_view(&self.db, &rec, &self.clock).waits
    }
    /// Runs that start when the clock shows this time. What changes now changes at this time.
    async fn tick(&self, cfg: &Arc<EvaConfig>, time: &str) -> Vec<String> {
        let at = self.clock.at(time);
        let rec = &routines::list_records(&self.db).unwrap()[0];
        let before = steps::of_routine(&self.db, rec)[0].state;
        steps::settle_chrome(&self.db, Some(self.loader.as_ref()), rec);
        if steps::of_routine(&self.db, rec)[0].state != before {
            self.db.open_conn().unwrap().execute("UPDATE setup_steps SET changed=?1", [at]).unwrap();
        }
        let mut outcomes = Vec::new();
        for done in routines::tick_custom(cfg, &self.db, &self.clock, Some(Arc::clone(&self.loader))) {
            let run = tokio::task::spawn_blocking(move || done.recv_timeout(Duration::from_secs(30)).unwrap()).await.unwrap();
            outcomes.push(run.outcome);
        }
        outcomes
    }
    fn cfg(&self, model: &str) -> EvaConfig {
        let workspace = self.dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        make_test_cfg(model, &workspace, &self.dir.path().join("unused"), &workspace)
    }
}

fn open(id: &str, url: &str) -> String {
    sse_tool_call(id, "agent_screen", &json!({"op": "open", "url": url}).to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routine_reads_listed_sites_in_its_own_tab_and_nothing_else_reaches_the_model() {
    let home = Home::new().await;
    let rec = home.routine(&["mail.example.com", "chat.example.com", "moved.example.com"]);
    home.connect().await;
    let (model, requests) = spawn_scripted_openai(vec![
        open("a", "https://mail.example.com/"),
        open("b", "https://bank.example.com/account-1234"),
        open("c", "https://chat.example.com/"),
        open("d", "https://moved.example.com/"),
        call("e", "list_pages", json!({})),
        sse_text("Two new mails."),
    ]);
    let (cfg, db, loader, id) = (home.cfg(&model), home.db.clone(), Arc::clone(&home.loader), rec.id.clone());
    let sites = rec.sites.clone();
    let result = tokio::task::spawn_blocking(move || {
        let reading = Reading { sites: &sites, chrome: Some(&id), given: Default::default() };
        run_routine_harness_turn_with_plugins(
            &cfg, &db, &dot_with_cap("eva", "orchestrator"), "", "run", "Read my mail.", "", &[], reading, 9, &AtomicBool::new(false), Some(loader),
        )
        .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(result.answer, "Two new mails.");
    assert_eq!(result.refused, [
        "Did not open bank.example.com. This routine may read only mail.example.com, chat.example.com, moved.example.com.",
        "Could not read chat.example.com: it asks for a sign-in. Sign in to it in Chrome, then press Open and check on this routine.",
        "Could not read moved.example.com: it moved to news.example.org, which this routine may not read. If it needs a sign-in: Sign in to it in Chrome, then press Open and check on this routine.",
    ]);
    let requests = requests.lock().unwrap();
    assert!(last_tool_result_in_request(&requests[1]).contains("Two new mails"));
    let sent = json!(*requests).to_string();
    assert!(sent.contains("reads in the person's own Chrome, in a tab that Eva opens for it"));
    // Neither other tabs, nor what is typed in a field, nor a site that was not listed.
    for hidden in ["1234 ", "Tab (", "typed secret", "another site", "Welcome back"] {
        assert!(!sent.contains(hidden), "{hidden}");
    }
    // The pages show the person's sign-ins, so nothing can carry them to another address.
    let tools: Vec<&str> = requests[0]["tools"].as_array().unwrap().iter().filter_map(|t| t["function"]["name"].as_str()).collect();
    assert!(tools.contains(&"agent_screen"));
    assert!(!["search_web", "read_page", LIVE_LOOKUP, "use_plugin_tool"].iter().any(|tool| tools.contains(tool)), "{tools:?}");
    // One tab of its own, closed again. The person's tab was never touched.
    assert_eq!(home.chrome.tabs(), [PRIVATE]);
    assert_eq!((home.chrome.called("new_page"), home.chrome.called("select_page")), (1, 0));
    // The sign-in that is missing shows on the routine, not on the agent's own browser.
    let kinds: Vec<(Kind, String, Status)> = steps::of_routine(&home.db, &rec).into_iter().map(|s| (s.kind, s.what, s.state)).collect();
    assert_eq!(kinds[1..], [(Kind::ChromeSite, "chat.example.com".to_owned(), Status::Failed)]);
    assert!(steps::of_agent(&home.db, "eva").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn chats_and_routines_share_one_connection_and_a_new_start_of_chrome_waits_for_the_person() {
    let home = Home::new().await;
    let rec = home.routine(&["mail.example.com"]);
    assert_eq!(home.waits(&rec.id), "Waits for your Allow in Chrome");
    // Looking never connects, so Chrome never asks while nobody is there.
    assert_eq!(home.made.load(Ordering::SeqCst), 0);
    for turn in ["one", "two"] {
        let (model, _) = spawn_scripted_openai(vec![call("a", "list_pages", json!({})), sse_text("Done.")]);
        let mut cfg = home.cfg(&model);
        cfg.agents.get_mut("eva").unwrap().plugins = Some(vec!["all".into()]);
        let mut pending = home.db.approval_ready.subscribe();
        let (db, loader, worker) = (home.db.clone(), Arc::clone(&home.loader), cfg.clone());
        let work = tokio::task::spawn_blocking(move || {
            run_harness_turn_with_plugins(
                &worker, &db, &dot_with_cap("eva", "orchestrator"), "eva", "chat", turn, "local-owner", "use my chrome",
                &crate::router::no_progress, &no_delta, &AtomicBool::new(false), Some(loader),
            )
            .unwrap();
        });
        let card = tokio::time::timeout(Duration::from_secs(20), pending.recv()).await.unwrap().unwrap();
        let owner = crate::approvals_exec::Decider { actor: "local-owner".into(), via: "api".into() };
        crate::approvals_exec::decide(&cfg, &home.db, &card, true, None, &owner, None).unwrap();
        work.await.unwrap();
        assert_eq!(home.made.load(Ordering::SeqCst), 1, "{turn}");
        assert_eq!(home.waits(&rec.id), "", "the routine uses the connection of the chat");
    }
    // Chrome starts again. Eva does not ask it for a connection by itself.
    *home.state.lock().unwrap() = Ok("second");
    assert_eq!(home.waits(&rec.id), "Waits for your Allow in Chrome");
    assert!(Tabs::for_routine(&home.db, &home.loader, &rec.id).is_err());
    assert_eq!(home.made.load(Ordering::SeqCst), 1);
    home.connect().await;
    assert_eq!((home.made.load(Ordering::SeqCst), home.waits(&rec.id).as_str()), (2, ""));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routine_waits_for_chrome_and_runs_once_when_it_is_possible_again() {
    let home = Home::new().await;
    let rec = home.routine(&["mail.example.com"]);
    let (model, _) = spawn_scripted_openai(vec![open("a", "https://mail.example.com/"), sse_text("Two new mails."), sse_text("Never.")]);
    let cfg = Arc::new(home.cfg(&model));
    *home.state.lock().unwrap() = Err(Problem::NotRunning);
    assert!(home.tick(&cfg, "07:01").await.is_empty());
    assert_eq!(home.waits(&rec.id), "Waits for Chrome to be opened on the computer that runs Eva");
    // The person is told once, with one sentence.
    assert!(home.tick(&cfg, "07:30").await.is_empty());
    let told = home.db.list_audit(50).unwrap().into_iter().filter(|line| line.action == "routine_notice").count();
    assert_eq!(told, 1);
    let refused = routines::run_now(&cfg, &home.db, &rec.id, &home.clock, Some(Arc::clone(&home.loader)), "owner").unwrap_err();
    assert_eq!(refused.1, "This routine waits for Chrome to be opened on the computer that runs Eva.");
    // Chrome is open again, but nobody chose Allow yet.
    *home.state.lock().unwrap() = Ok("second");
    assert!(home.tick(&cfg, "08:00").await.is_empty());
    home.connect().await;
    assert_eq!(home.tick(&cfg, "08:10").await, ["done"]);
    assert!(home.tick(&cfg, "08:20").await.is_empty());
    assert_eq!(home.chrome.tabs(), [PRIVATE]);
    let last = routines::last_run(&home.db, &rec.id, false).unwrap();
    assert_eq!((last.summary.as_str(), last.scheduled_for.as_deref()), ("Two new mails.", Some("2026-12-04T07:00:00+00:00")));
}

#[tokio::test(flavor = "multi_thread")]
async fn one_click_ends_it_for_a_routine_and_stop_sharing_ends_it_for_all() {
    let home = Home::new().await;
    let (one, two) = (home.routine(&["mail.example.com"]), home.routine(&["mail.example.com"]));
    home.connect().await;
    let tabs = |rec: &CustomRoutineRecord| Tabs::for_routine(&home.db, &home.loader, &rec.id);
    let mut left = tabs(&one).unwrap();
    use crate::agent_screen::sites::Pages;
    left.open("https://mail.example.com/").unwrap();
    assert!(left.read().unwrap().is_some());
    routines::end_chrome(&home.db, &one.id).unwrap();
    // An agent that the person limited to other apps reads nothing there either.
    let limits = |options: &str| {
        let sql = "INSERT OR REPLACE INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('eva',1,'',0,0,?1)";
        home.db.open_conn().unwrap().execute(sql, [options]).unwrap();
    };
    limits(r#"{"tools":{"accounts":[],"servers":[],"skills":[]}}"#);
    assert_eq!(tabs(&two).err().unwrap(), "This agent may not use My Chrome. Allow it under Skills & apps in Agents.");
    limits(&json!({"tools": {"accounts": [home.account], "servers": [], "skills": []}}).to_string());
    assert!(tabs(&two).is_ok());

    // It ends in the middle of a run too, and never falls back to another browser.
    assert_eq!(left.read().unwrap_err(), "This routine may no longer read in your Chrome.");
    assert_eq!(home.saved(&one.id).browser, Browser::Ended);
    assert_eq!(home.waits(&one.id), "Waits for a browser you choose for it");
    assert!(tabs(&one).is_err());
    drop(left);
    assert_eq!(home.chrome.tabs(), [PRIVATE]);

    left = tabs(&two).unwrap();
    left.open("https://mail.example.com/").unwrap();
    store(home.dir.path()).set_account_engines(&home.account, false, &BTreeSet::new()).unwrap();
    assert_eq!(left.read().unwrap_err(), "My Chrome is no longer shared with Eva.");
    assert_eq!(home.waits(&two.id), "Waits for My Chrome to be shared with Eva");
    // The connection itself closes a moment later, and Eva's tab with it.
    let end = Instant::now() + Duration::from_secs(10);
    while home.chrome.tabs().len() > 1 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(home.chrome.tabs(), [PRIVATE]);
    store(home.dir.path()).set_account_engines(&home.account, true, &BTreeSet::new()).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(home.waits(&two.id), "Waits for your Allow in Chrome");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routine_changes_its_browser_by_a_click_and_keeps_what_it_needs() {
    let home = Home::new().await;
    let rec = home.routine(&["mail.example.com", "news.example.com"]);
    steps::need(&home.db, "eva", &rec.id, "chrome_site", &["mail.example.com".into()]).unwrap();
    let choose = |browser| steps::choose(&home.db, &home.loader, &rec.id, browser, "owner").unwrap();
    let open = || steps::of_routine(&home.db, &home.saved(&rec.id)).into_iter().map(|s| (s.kind, s.what)).collect::<Vec<_>>();
    let mail = || "mail.example.com".to_owned();
    assert_eq!(open(), [(Kind::Chrome, String::new()), (Kind::ChromeSite, mail())]);

    // The agent gets its own browser, which is a new version of its settings.
    let revision = || crate::agent_spaces::load(&home.db, "eva").unwrap().map_or(0, |p| p.revision);
    let before = revision();
    choose(Browser::Own);
    assert_eq!((home.saved(&rec.id).browser, open()), (Browser::Own, vec![(Kind::SignIn, mail())]));
    assert!(revision() > before);
    assert_eq!(home.waits(&rec.id), "Waits for the sign-in to mail.example.com");

    // A site that was only looked at in Chrome needs no sign-in in the other browser either.
    choose(Browser::MyChrome);
    home.db.open_conn().unwrap().execute("UPDATE setup_steps SET state='done' WHERE kind='chrome_site'", []).unwrap();
    steps::need(&home.db, "eva", &rec.id, "chrome_site", &["news.example.com".into()]).unwrap();
    let looked = "UPDATE setup_steps SET state='done',note='It opens without asking for a sign-in.' WHERE what='news.example.com'";
    home.db.open_conn().unwrap().execute(looked, []).unwrap();
    choose(Browser::Own);
    assert_eq!(open(), [(Kind::SignIn, mail())]);

    // Back again, and after an end as well. The websites stay the same all the time.
    for _ in 0..2 {
        choose(Browser::MyChrome);
        assert_eq!((home.saved(&rec.id).browser, open()), (Browser::MyChrome, vec![(Kind::Chrome, String::new()), (Kind::ChromeSite, mail())]));
        choose(Browser::Ended);
        assert_eq!(home.saved(&rec.id).browser, Browser::Ended);
    }
    assert_eq!(home.saved(&rec.id).sites, ["mail.example.com", "news.example.com"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_person_at_this_computer_lets_a_routine_into_their_chrome() {
    let home = Home::new().await;
    let refused = |input: &RoutineInput| {
        let error = routines::validate_input(&home.db, input, Some(home.loader.as_ref())).err().unwrap();
        (error.field, error.message)
    };
    // The request says so itself, and that does not count.
    let (field, why) = refused(&input(&["mail.example.com"]));
    assert_eq!((field, why.as_str()), ("browser", "Only you can let a routine read in your Chrome, in Eva on the computer that runs it."));
    let (field, _) = refused(&RoutineInput { chosen_here: true, ..input(&[]) });
    assert_eq!(field, "sites", "every website is named");

    // A later change keeps the yes for what it covered, and not for more.
    let rec = home.routine(&["mail.example.com", "chat.example.com"]);
    let change = |sites: &[&str]| {
        let input = RoutineInput { browser: None, ..input(sites) };
        routines::change(None, &home.db, &rec.id, input, &home.clock, Some(Arc::clone(&home.loader)), "owner")
    };
    assert_eq!(change(&["mail.example.com"]).unwrap().browser, Browser::MyChrome);
    let (_, field, why) = change(&["mail.example.com", "news.example.com"]).unwrap_err();
    assert!(field == Some("sites") && why.contains("change it in Eva on the computer that runs it"), "{why}");
    assert_eq!(home.saved(&rec.id).sites, ["mail.example.com"]);

    // Without a website it is over, and a later one needs a new choice.
    assert_eq!(change(&[]).unwrap().browser, Browser::Own);
    assert!(change(&["mail.example.com"]).unwrap_err().2.contains("This agent has no browser yet"));

    // A word this Eva does not know never opens a browser.
    home.db.open_conn().unwrap().execute("UPDATE custom_routines SET browser='later'", []).unwrap();
    assert_eq!(home.saved(&rec.id).browser, Browser::Ended);
    // Neither does an account in the list of a routine.
    let plugin = RoutineInput { plugins: Some(vec![home.account.clone()]), chosen_here: true, ..input(&["mail.example.com"]) };
    assert_eq!(refused(&plugin).0, "plugins");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_button_opens_the_sites_and_leaves_the_ones_that_need_the_person() {
    let home = Home::new().await;
    let rec = home.routine(&["mail.example.com", "chat.example.com"]);
    let check = || {
        steps::check_sites(&home.db, &home.loader, &rec.id).unwrap();
        let steps = steps::of_routine(&home.db, &rec);
        assert_eq!(steps[0].kind, Kind::Chrome);
        steps[1..].iter().map(|s| (s.what.clone(), s.state)).collect::<Vec<_>>()
    };
    let (mail, chat) = ("mail.example.com".to_owned(), "chat.example.com".to_owned());
    assert_eq!(tokio::task::block_in_place(check), [(mail.clone(), Status::Done), (chat.clone(), Status::Open)]);
    // The signed-in site was closed again. The other one is in front of the person.
    assert_eq!((home.chrome.tabs(), home.chrome.called("select_page")), (vec![PRIVATE.to_owned(), "https://chat.example.com/".into()], 1));
    assert_eq!(home.waits(&rec.id), "Waits for the sign-in to chat.example.com");
    // They sign in there and press the button again. The tab they used stays theirs.
    home.chrome.pages.lock().unwrap().insert("https://chat.example.com/", Page {
        title: "Chat", children: vec![json!({"role": "StaticText", "name": "Hello again"})], ..Page::default()
    });
    assert_eq!(tokio::task::block_in_place(check), [(mail.clone(), Status::Done), (chat.clone(), Status::Done)]);
    assert_eq!(home.chrome.tabs().len(), 2);
    assert_eq!(home.waits(&rec.id), "");
    let at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    assert!(steps::ready_since(&steps::of_routine(&home.db, &rec)).is_some_and(|ready| ready.to_rfc3339_opts(SecondsFormat::Millis, true) <= at));
    // A site that gives no clear answer is named and holds nothing back.
    home.chrome.pages.lock().unwrap().insert("https://chat.example.com/", Page { lands: "https://news.example.org/home", title: "Elsewhere",
        children: vec![json!({"role": "StaticText", "name": "another site"})] });
    assert_eq!(tokio::task::block_in_place(check), [(mail, Status::Done), (chat, Status::Done)]);
    let left = steps::of_routine(&home.db, &rec);
    assert!(left[2].note.starts_with("Eva could not check this sign-in."), "{}", left[2].note);
    assert_eq!((home.waits(&rec.id), steps::missing(&left)), (String::new(), String::new()));
    // A run that is asked for a sign-in there says so again.
    steps::site_answered(&home.db, "eva", &rec.id, "chat.example.com", steps::Shown::SignIn);
    assert_eq!(steps::missing(&steps::of_routine(&home.db, &rec)), "sign in to chat.example.com");
}

//! The sign-ins with a made-up computer: a made-up Codex, a browser that only writes down what it
//! was given, and no server and no program of whoever runs the tests.

#[path = "../../../eva-model-codex/tests/fake/mod.rs"]
#[allow(dead_code)]
mod fake;
#[path = "../../../eva-signin-openai/tests/provider/mod.rs"]
#[allow(dead_code)]
mod provider;

use super::here::Here;
use super::list::{sorted, State};
use super::{out, run, Done, Place};
use eva_endpoints::{KeyTrouble, ModelFacts};
use eva_plugins::openrouter::{Begun, NoKey};
use eva_plugins::sign_ins::{Program, ALL};
use eva_plugins::{MemoryVault, Vault, VaultError, VAULT_SERVICE};
use eva_tui::testing::{key, press, Reader, Term};
use eva_tui::{Depth, KeyCode, Motion, Paint, Signs};
use eva_turns::codex::Servers;
use fake::{Codex, Kind};
use serde_json::{json, Value};
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Computer {
    programs: Mutex<Vec<&'static str>>,
    far: bool,
    /// What the browser was given. `None` when no window can open here.
    opened: Option<Mutex<Vec<String>>>,
    servers: Arc<Servers>,
    installs: bool,
    patience: Duration,
    /// The services that answer: their address, the key that they know, and their models.
    services: Vec<(&'static str, &'static str, Vec<&'static str>)>,
    /// Which service was asked about which key.
    asked: Mutex<Vec<(String, String)>>,
    vault: Arc<MemoryVault>,
    /// No key store opens, as over SSH.
    no_store: bool,
    /// How long a service takes to answer.
    slow: Duration,
    /// What the programs of the vendors were started with.
    ran: Mutex<Vec<String>>,
    /// Whether somebody is signed in to them, and what a login of theirs makes of it.
    signed: Mutex<Option<bool>>,
    login_works: bool,
    project: Mutex<Option<String>>,
    /// Who the person is at the made-up OpenAI, when the browser goes there by itself.
    person: Option<&'static str>,
}

/// One key store for a whole test.
struct Shared(Arc<MemoryVault>);

impl Vault for Shared {
    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), VaultError> {
        self.0.put(service, account, value)
    }
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, VaultError> {
        self.0.get(service, account)
    }
    fn delete(&self, service: &str, account: &str) -> Result<(), VaultError> {
        self.0.delete(service, account)
    }
    fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
        self.0.has(service, account)
    }
}

impl Here for Computer {
    fn find(&self, program: &str) -> Option<PathBuf> {
        self.programs.lock().unwrap().contains(&program).then(|| program.into())
    }
    fn far(&self) -> bool {
        self.far
    }
    fn open(&self, url: &str) -> Result<(), String> {
        let opened = self.opened.as_ref().ok_or("No window can open here.")?;
        opened.lock().unwrap().push(url.into());
        if let Some(person) = self.person {
            let url = url.to_string();
            std::thread::spawn(move || provider::browser(&url, person));
        }
        Ok(())
    }
    fn codex(&self) -> Arc<Servers> {
        Arc::clone(&self.servers)
    }
    fn servers(&self) -> Vec<(String, usize)> {
        vec![("Demo server".into(), 3)]
    }
    fn install(&self, command: &str) -> bool {
        let program = [("https://chatgpt.com/codex/install", "codex"), ("https://claude.ai/install", "claude"), ("https://cursor.com/install", "cursor-agent"), ("npm install -g @qwen-code/qwen-code", "qwen")].into_iter().find(|(from, _)| command.contains(from));
        let program = program.unwrap_or_else(|| panic!("{command}")).1;
        if self.installs {
            self.programs.lock().unwrap().push(program);
        }
        self.installs
    }
    fn patience(&self) -> Duration {
        self.patience
    }
    fn check(&self, address: &str, key: &str) -> Result<Vec<(String, ModelFacts)>, KeyTrouble> {
        self.asked.lock().unwrap().push((address.into(), key.into()));
        std::thread::sleep(self.slow);
        let (_, _, models) = self.services.iter().find(|(at, known, _)| *at == address && *known == key).ok_or(KeyTrouble::Refused)?;
        Ok(models.iter().map(|model| (model.to_string(), ModelFacts::default())).collect())
    }
    fn check_vertex(&self, key: &str, _: &str) -> Result<(), String> {
        if key == "demo-vertex-key" { Ok(()) } else { Err("Google does not take this key.".into()) }
    }

    fn check_service_account(&self, path: &std::path::Path) -> Result<(), String> {
        if path.is_file() { Ok(()) } else { Err("Service account file not found.".into()) }
    }
    fn exchange(&self, _: &Begun, code: &str) -> Result<String, NoKey> {
        if code == "demo-code" { Ok("sk-or-demo-from-page".into()) } else { Err(NoKey::Code) }
    }
    fn vault(&self, data: &Path) -> Box<dyn Vault> {
        if self.no_store {
            return Box::new(eva_plugins::WithFile::new(eva_plugins::UnavailableVault, data));
        }
        Box::new(Shared(Arc::clone(&self.vault)))
    }
    fn run(&self, program: &Program, args: &[&str]) -> bool {
        self.ran.lock().unwrap().push(format!("{} {}", program.command, args.join(" ")));
        if self.login_works {
            *self.signed.lock().unwrap() = Some(args != program.logout);
        }
        self.login_works
    }
    fn signed_in(&self, _: &Program) -> Option<bool> {
        *self.signed.lock().unwrap()
    }
    fn google_signed_in(&self) -> bool {
        *self.signed.lock().unwrap() == Some(true)
    }
    fn project(&self) -> Option<String> {
        self.project.lock().unwrap().clone()
    }
    fn usual_project(&self) -> Option<String> {
        Some("demo-project".into())
    }
    fn set_project(&self, project: &str) -> Result<(), String> {
        *self.project.lock().unwrap() = Some(project.into());
        Ok(())
    }
}

fn computer(codex: &Codex) -> Computer {
    Computer {
        programs: Mutex::new(vec!["codex"]),
        far: false,
        opened: Some(Mutex::default()),
        servers: Servers::new(codex.clone()),
        installs: false,
        patience: Duration::from_secs(20),
        services: vec![("https://openrouter.ai/api/v1", "sk-or-demo-from-page", vec!["demo/large", "openrouter/auto", "demo/embed"]), ("https://api.openai.com/v1", "sk-proj-demo-0001", vec!["demo-small", "demo-large"])],
        asked: Mutex::default(),
        vault: Arc::default(),
        no_store: false,
        slow: Duration::ZERO,
        ran: Mutex::default(),
        signed: Mutex::new(Some(false)),
        login_works: true,
        project: Mutex::default(),
        person: None,
    }
}

/// A computer with a folder for Eva's data.
fn at_home(computer: Computer) -> (Place, Arc<Computer>, tempfile::TempDir) {
    let data = tempfile::tempdir().unwrap();
    let (mut place, here) = place(computer);
    place.data = data.path().into();
    (place, here, data)
}

fn paste(text: &str) -> eva_tui::Event {
    eva_tui::Event::Paste(text.into())
}

fn enter() -> eva_tui::Event {
    press(KeyCode::Enter)
}

fn place(computer: Computer) -> (Place, Arc<Computer>) {
    let here = Arc::new(computer);
    let mut place = Place::here(std::path::Path::new("/nowhere"));
    place.here = here.clone();
    (place, here)
}

/// A Codex that nobody is signed in to, and what comes of a sign-in.
fn signed_out(end: Option<Value>) -> Codex {
    let mut codex = Codex::new(Kind::Isolates, vec![]);
    codex.account = Value::Null;
    codex.login = end;
    codex.after = Some(json!({"type": "chatgpt", "email": "owner@example.com", "planType": "plus"}));
    codex
}

fn worked() -> Option<Value> {
    Some(json!({"loginId": "demo-login", "success": true}))
}

#[test]
fn a_browser_signs_in_and_the_models_come_next() {
    let codex = signed_out(worked());
    let (place, here) = place(computer(&codex));
    let (mut screen, paper) = Reader::sit((80, 24), vec![]);
    assert_eq!(run(&mut screen, &place, "codex").unwrap(), Done::Models("chatgpt".into()));
    assert_eq!(*here.opened.as_ref().unwrap().lock().unwrap(), ["https://auth.openai.com/oauth/authorize?state=demo"]);
    let seen = paper.text();
    assert!(seen.contains("Your browser shows the sign-in page of OpenAI") && seen.contains("ChatGPT is signed in · Plus."), "{seen}");
}

#[test]
fn over_ssh_and_without_a_browser_there_is_a_code_and_no_window() {
    for far in [true, false] {
        let codex = signed_out(worked());
        let (place, here) = place(Computer { far, opened: far.then(Mutex::default), ..computer(&codex) });
        let (mut screen, paper) = Reader::sit((80, 24), vec![]);
        assert_eq!(run(&mut screen, &place, "codex").unwrap(), Done::Models("chatgpt".into()));
        let seen = paper.text();
        assert!(seen.contains("https://auth.openai.com/codex/device") && seen.contains("ABCD-1234"), "{seen}");
        assert_eq!(seen.contains("No browser opens on this computer"), !far, "{seen}");
        assert!(here.opened.as_ref().is_none_or(|opened| opened.lock().unwrap().is_empty()));
    }
    let codex = signed_out(worked());
    let (place, _) = place(computer(&codex));
    let (mut screen, paper) = Reader::sit((80, 24), vec![]);
    assert_eq!(run(&mut screen, &place, "chatgpt code").unwrap(), Done::Models("chatgpt".into()));
    assert!(paper.text().contains("ABCD-1234"));
}

#[test]
fn a_sign_in_that_is_stopped_runs_out_or_is_refused_changes_nothing() {
    let codex = signed_out(None);
    let (stopped, _) = place(computer(&codex));
    let (mut screen, paper) = Reader::sit((80, 24), vec![("Esc stops", vec![press(KeyCode::Esc)])]);
    assert_eq!(run(&mut screen, &stopped, "codex").unwrap(), Done::Stay);
    assert!(paper.text().contains("The sign-in was stopped. Nothing was changed."), "{}", paper.text());

    let (late, _) = place(Computer { patience: Duration::from_millis(60), ..computer(&codex) });
    let (mut screen, paper) = Reader::sit((80, 24), vec![]);
    assert_eq!(run(&mut screen, &late, "codex").unwrap(), Done::Stay);
    assert!(paper.text().contains("Nobody confirmed the sign-in in time."), "{}", paper.text());

    let codex = signed_out(Some(json!({"loginId": "demo-login", "success": false, "error": "Access denied"})));
    let (refused, _) = place(computer(&codex));
    let (mut screen, paper) = Reader::sit((80, 24), vec![]);
    assert_eq!(run(&mut screen, &refused, "codex").unwrap(), Done::Stay);
    assert!(paper.text().contains("Codex says: Access denied."), "{}", paper.text());
}

#[test]
fn another_account_than_before_is_named() {
    let mut codex = signed_out(worked());
    codex.account = json!({"type": "chatgpt", "email": "studio@example.com", "planType": "pro"});
    let (place, _) = place(computer(&codex));
    let (mut screen, paper) = Reader::sit((80, 24), vec![("ChatGPT is signed in · Pro.", vec![press(KeyCode::Down), press(KeyCode::Enter)])]);
    assert_eq!(run(&mut screen, &place, "codex").unwrap(), Done::Models("chatgpt".into()));
    let seen = paper.text();
    assert!(seen.contains("signed in · Plus.") && seen.contains("another account than before: owner@example.com"), "{seen}");
}

#[test]
fn a_missing_program_is_offered_with_the_command_of_its_vendor() {
    for yes in [true, false] {
        let codex = signed_out(worked());
        let (place, here) = place(Computer { programs: Mutex::default(), installs: true, ..computer(&codex) });
        let key = if yes { KeyCode::Enter } else { KeyCode::Esc };
        let (mut screen, paper) = Reader::sit((100, 24), vec![("Install it now?", vec![press(key)])]);
        let done = run(&mut screen, &place, "codex").unwrap();
        let seen = paper.text();
        assert!(seen.contains("This way needs Codex, OpenAI's program"), "{seen}");
        // The made-up terminal cannot be lent, so the person reads the command.
        assert_eq!(seen.contains("Run this in a shell"), yes, "{seen}");
        assert_eq!(done, Done::Stay);
        assert!(here.programs.lock().unwrap().is_empty());
        assert!(codex.got("account/login/start").is_empty());
    }
}

#[test]
fn what_is_ready_stands_first_and_typing_finds_the_rest() {
    let ready: Vec<State> = ALL.iter().map(|one| if one.id == "local" { State::Ready("here".into()) } else { State::Asking }).collect();
    assert_eq!(ALL[sorted(&ready)[0]].id, "local");

    let codex = signed_out(None);
    let (place, _) = place(computer(&codex));
    let (mut screen, paper) = Reader::sit((80, 24), vec![("Demo server · 3 models", vec![press(KeyCode::Up), press(KeyCode::Enter)])]);
    assert_eq!(run(&mut screen, &place, "").unwrap(), Done::Models("this computer *".into()));
    let seen = paper.text();
    assert!(seen.contains("ChatGPT") && seen.contains("your plan, in the browser") && seen.contains("sign in"), "{seen}");
    let (mut screen, _) = Reader::sit((80, 24), vec![("Sign in", vec![press(KeyCode::Esc)])]);
    assert_eq!(run(&mut screen, &place, "").unwrap(), Done::Back);
}

#[test]
fn signing_out_asks_first_because_codex_is_signed_out_everywhere() {
    let codex = Codex::new(Kind::Isolates, vec![]);
    let (place, _) = place(computer(&codex));
    let (mut screen, _) = Reader::sit((80, 24), vec![("in every program", vec![press(KeyCode::Down), press(KeyCode::Enter)])]);
    assert_eq!(out(&mut screen, &place, "chatgpt").unwrap(), Done::Back);
    assert!(codex.got("account/logout").is_empty());
    let (mut screen, paper) = Reader::sit((80, 24), vec![("in every program", vec![press(KeyCode::Enter)])]);
    assert_eq!(out(&mut screen, &place, "chatgpt").unwrap(), Done::Stay);
    assert_eq!(codex.got("account/logout").len(), 1);
    assert!(paper.text().contains("Signed out of ChatGPT."));
}

#[test]
fn a_key_is_checked_once_with_its_service_and_stays_hidden() {
    let (place, here, data) = at_home(computer(&signed_out(None)));
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Paste your key", vec![paste("sk-proj-demo-0001"), enter()])]);
    // Eva knows no good beginning of OpenAI, so the list of its models comes, and the key is kept already.
    assert_eq!(run(&mut screen, &place, "key").unwrap(), Done::Models("openai *".into()));
    let seen = paper.text();
    assert!(!seen.contains("demo-0001") && seen.contains("This is a key of OpenAI.") && seen.contains("OpenAI is ready."), "{seen}");
    assert_eq!(*here.asked.lock().unwrap(), [("https://api.openai.com/v1".to_string(), "sk-proj-demo-0001".to_string())]);
    let config = std::fs::read_to_string(data.path().join("eva.toml")).unwrap();
    assert!(!config.contains("demo-0001") && config.contains("demo-small"), "{config}");
    let lanes = crate::front::models::lanes(data.path());
    assert_eq!((lanes.len(), lanes[0].id.as_str()), (1, "openai"));

    // The other models are in the list, and none of them needs an entry of its own.
    let (mut screen, _) = Reader::sit((100, 30), vec![("OpenAI has a key here.", vec![enter()])]);
    assert_eq!(run(&mut screen, &place, "openai").unwrap(), Done::Models("openai *".into()));
    let found = crate::front::models::find(data.path(), "demo-large").unwrap();
    assert_eq!((found.lane.as_str(), found.model.as_str()), ("openai", "demo-large"));

    // A model that somebody added by hand takes the same key, and the first one that goes leaves it there.
    let slot = |at: usize| match &lanes[at].key_spec.as_ref().unwrap().source {
        eva_doctor::LaneKeySource::Vault(slot) => slot.clone(),
        other => panic!("{other:?}"),
    };
    crate::lanes_cmd::add_lane_to_config(&data.path().join("eva.toml"), "openai-2", "https://api.openai.com/v1", "demo-large", crate::lanes_cmd::AddKeySource::Vault(&slot(0))).unwrap();
    let vault = Shared(Arc::clone(&here.vault));
    crate::lanes_cmd::remove_lane_from_config(&data.path().join("eva.toml"), "openai-2", &vault).unwrap();
    assert!(vault.has(VAULT_SERVICE, &slot(0)).unwrap());

    let (mut screen, paper) = Reader::sit((100, 30), vec![("Take away the key of OpenAI", vec![enter()])]);
    assert_eq!(out(&mut screen, &place, "openai").unwrap(), Done::Stay);
    assert!(paper.text().contains("The key of OpenAI is gone from this computer."));
    assert!(!vault.has(VAULT_SERVICE, &slot(0)).unwrap() && crate::front::models::lanes(data.path()).is_empty());
}

#[test]
fn a_key_that_is_refused_or_belongs_to_a_plan_is_not_kept() {
    let (place, here, data) = at_home(computer(&signed_out(None)));
    let (mut screen, paper) = Reader::sit((100, 30), vec![
        ("Paste your key", vec![paste("sk-proj-wrong-0002"), enter()]),
        ("OpenAI does not take this key. Nothing was kept.", vec![press(KeyCode::Esc)]),
    ]);
    assert_eq!(run(&mut screen, &place, "openai").unwrap(), Done::Back);
    assert!(!paper.text().contains("wrong-0002"));
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Paste your key", vec![paste("sk-ant-oat01-demo"), enter()])]);
    assert_eq!(run(&mut screen, &place, "key").unwrap(), Done::Stay);
    assert!(paper.text().contains("That is the token of a Claude plan."), "{}", paper.text());
    // Nobody but the person says whose key this is, and only one service gets to see it.
    let (mut screen, _) = Reader::sit((100, 30), vec![("Paste your key", vec![paste("sk-0123456789"), enter()]), ("Whose key is it?", vec![press(KeyCode::Esc)])]);
    assert_eq!(run(&mut screen, &place, "key").unwrap(), Done::Back);
    assert_eq!(here.asked.lock().unwrap().len(), 1);
    assert!(!data.path().join("eva.toml").exists());
}

#[test]
fn a_key_that_is_typed_behind_the_command_is_not_taken_and_one_in_the_list_is_hidden() {
    let (place, here, _data) = at_home(computer(&signed_out(None)));
    let (mut screen, paper) = Reader::sit((100, 30), vec![]);
    assert_eq!(run(&mut screen, &place, "openai sk-proj-demo-0001").unwrap(), Done::Stay);
    assert!(paper.text().contains("That looks like a key,") && !paper.text().contains("demo-0001"));
    assert!(here.asked.lock().unwrap().is_empty());
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Sign in", vec![paste("sk-proj-demo-0001"), enter()])]);
    assert_eq!(run(&mut screen, &place, "").unwrap(), Done::Models("openai *".into()));
    assert!(!paper.text().contains("demo-0001"), "{}", paper.text());
}

#[test]
fn a_key_behind_the_command_never_reaches_the_history() {
    let hidden = |text: &str| super::hide(text.into()).text;
    assert_eq!(hidden("/login openai sk-proj-demo-0001"), "/login openai ••••••••");
    assert_eq!(hidden("/login ~/my keys/vertex key.txt"), "/login ••••••••");
    assert_eq!(hidden("/login vertex ~/my keys/vertex key.txt"), "/login vertex ••••••••");
    assert_eq!(hidden(r#"/login google-cloud "C:\Users\user\my keys\sa.json""#), "/login google-cloud ••••••••");
    assert_eq!(hidden("/logout /opt/keys/sa.json"), "/logout ••••••••");
    for text in ["/login chatgpt code", "/login google-cloud", "/login z.ai", "/loginsk-proj-demo-0001", "what is sk-proj-demo-0001?", ""] {
        assert_eq!(hidden(text), text);
    }
}

/// What a browser does with the page after the person said yes there.
fn come_back(page: &str, code: &str) {
    let page = url::Url::parse(page).unwrap();
    let of = |name: &str| page.query_pairs().find(|(key, _)| key == name).unwrap().1.into_owned();
    let back = url::Url::parse(&of("callback_url")).unwrap();
    let port = back.port().unwrap();
    let ask = |state: &str, host: &str| {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(stream, "GET {}?code={code}&state={state} HTTP/1.1\r\nHost: {host}\r\n\r\n", back.path()).unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        answer
    };
    let here = format!("localhost:{port}");
    assert!(ask("somebody-else", &here).starts_with("HTTP/1.1 404"));
    assert!(ask(&of("state"), "example.com").starts_with("HTTP/1.1 404"), "a page of somebody else");
    let answer = ask(&of("state"), &here);
    assert!(answer.starts_with("HTTP/1.1 200") && answer.contains("OpenRouter said yes.") && !answer.contains(code), "{answer}");
}

#[test]
fn openrouter_gives_a_key_through_the_browser_and_only_its_own_answer_counts() {
    let (place, here, data) = at_home(computer(&signed_out(None)));
    let browser = Arc::clone(&here);
    let person = std::thread::spawn(move || loop {
        if let Some(page) = browser.opened.as_ref().unwrap().lock().unwrap().first() {
            return come_back(page, "demo-code");
        }
        std::thread::sleep(Duration::from_millis(5));
    });
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Sign in in the browser", vec![enter()])]);
    assert_eq!(run(&mut screen, &place, "openrouter").unwrap(), Done::Models("openrouter/auto".into()));
    person.join().unwrap();
    let seen = paper.text();
    assert!(seen.contains("OpenRouter is ready.") && seen.contains("https://openrouter.ai/auth?code_challenge=") && !seen.contains("demo-from-page") && !seen.contains("demo/embed"), "{seen}");
    assert!(!std::fs::read_to_string(data.path().join("eva.toml")).unwrap().contains("demo-from-page"));
}

#[test]
fn openrouter_without_a_browser_takes_a_code_and_a_wrong_one_or_a_stop_keeps_nothing() {
    for (far, code) in [(true, "demo-code"), (true, "old-code"), (false, "demo-code")] {
        let (place, here, data) = at_home(Computer { far, opened: far.then(Mutex::default), ..computer(&signed_out(None)) });
        let good = code == "demo-code";
        let steps = vec![("Sign in in the browser", vec![enter()]), ("Paste the code", vec![paste(code), enter()])];
        let (mut screen, paper) = Reader::sit((100, 30), steps);
        let done = run(&mut screen, &place, "openrouter").unwrap();
        assert_eq!(done == Done::Models("openrouter/auto".into()), good, "{}", paper.text());
        assert_eq!(paper.text().contains("does not take this code"), !good);
        assert!(!paper.text().contains(code) && here.opened.as_ref().is_none_or(|opened| opened.lock().unwrap().is_empty()));
        assert_eq!(data.path().join("eva.toml").exists(), good);
    }
    for late in [true, false] {
        let patience = if late { Duration::from_millis(60) } else { Duration::from_secs(20) };
        let (place, _, data) = at_home(Computer { patience, ..computer(&signed_out(None)) });
        let mut steps = vec![("Sign in in the browser", vec![enter()])];
        if !late {
            steps.push(("Esc stops", vec![press(KeyCode::Esc)]));
        }
        let (mut screen, paper) = Reader::sit((100, 30), steps);
        assert_eq!(run(&mut screen, &place, "openrouter").unwrap(), Done::Stay);
        assert!(paper.text().contains(if late { "Nobody said yes in time." } else { "The sign-in was stopped." }), "{}", paper.text());
        assert!(!data.path().join("eva.toml").exists());
    }
}

#[test]
fn claude_signs_in_through_its_own_program_and_eva_only_asks_whether_it_did() {
    let claude = |works: bool, signed: bool| Computer { programs: Mutex::new(vec!["claude"]), signed: Mutex::new(Some(signed)), login_works: works, ..computer(&signed_out(None)) };
    let (home, here, _data) = at_home(claude(true, false));
    let (mut screen, paper) = Reader::sit_and_lend((100, 30), vec![]);
    let done = run(&mut screen, &home, "claude").unwrap();
    assert!(matches!(done, Done::Through(one) if one.id == "claude"), "{}", paper.text());
    assert_eq!(*here.ran.lock().unwrap(), ["claude auth login"]);
    assert!(paper.text().contains("Claude Code signs in by itself now.") && paper.text().contains("Claude Code is signed in."));

    // The person stopped it, or the vendor said no.
    let (home, _, _data) = at_home(claude(false, false));
    let (mut screen, paper) = Reader::sit_and_lend((100, 30), vec![]);
    assert_eq!(run(&mut screen, &home, "claude").unwrap(), Done::Stay);
    assert!(paper.text().contains("Nobody is signed in to Claude Code."), "{}", paper.text());

    // Whoever is there already is asked nothing.
    let (home, here, _data) = at_home(claude(true, true));
    let (mut screen, _) = Reader::sit_and_lend((100, 30), vec![("Claude Code is signed in.", vec![enter()])]);
    assert!(matches!(run(&mut screen, &home, "claude").unwrap(), Done::Through(_)));
    assert!(here.ran.lock().unwrap().is_empty());
    let (mut screen, _) = Reader::sit_and_lend((100, 30), vec![("Sign out of Claude Code?", vec![enter()])]);
    assert_eq!(out(&mut screen, &home, "claude").unwrap(), Done::Stay);
    assert_eq!(*here.ran.lock().unwrap(), ["claude auth logout"]);

    // A missing program is installed by its vendor's command, and the sign-in goes on by itself.
    let (home, here, _data) = at_home(Computer { programs: Mutex::default(), installs: true, ..claude(true, false) });
    let (mut screen, _) = Reader::sit_and_lend((100, 30), vec![("Install it now?", vec![enter()])]);
    assert!(matches!(run(&mut screen, &home, "claude").unwrap(), Done::Through(_)));
    assert_eq!(*here.ran.lock().unwrap(), ["claude auth login"]);
}

#[test]
fn google_cloud_signs_in_through_gcloud_and_needs_a_project() {
    let (home, here, _data) = at_home(Computer { programs: Mutex::new(vec!["gcloud"]), far: true, ..computer(&signed_out(None)) });
    let down = || press(KeyCode::Down);
    let (mut screen, paper) = Reader::sit_and_lend((100, 30), vec![
        ("Google sign-in (runs out from time to time)", vec![down(), down(), enter()]),
        ("Which Google Cloud project", vec![enter()]),
    ]);
    assert_eq!(run(&mut screen, &home, "google-cloud").unwrap(), Done::Models(eva_model_vertex::GEMINI_CHOICES[0].into()), "{}", paper.text());
    let text = paper.text();
    let i_key = text.find("API key").expect("API key choice");
    let i_sa = text.find("Service account file").expect("Service account choice");
    let i_sign = text.find("Google sign-in (runs out from time to time)").expect("Google sign-in choice");
    assert!(i_key < i_sa && i_sa < i_sign, "wrong order:\n{text}");
    assert_eq!(*here.ran.lock().unwrap(), ["gcloud auth application-default login --no-launch-browser"]);
    assert_eq!(here.project.lock().unwrap().as_deref(), Some("demo-project"));
}

#[test]
fn google_cloud_login_takes_key_file_path_without_copying_secret() {
    let (home, _here, data) = at_home(computer(&signed_out(None)));
    let key_dir = data.path().join("my keys");
    std::fs::create_dir_all(&key_dir).unwrap();
    let key_file = key_dir.join("vertex key.txt");
    std::fs::write(&key_file, "demo-vertex-key\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let path_str = key_file.to_string_lossy().to_string();
    let (mut screen, paper) = Reader::sit((100, 30), vec![
        ("Google Cloud (Gemini)", vec![enter()]),
        ("Paste your key of Vertex AI", vec![paste(&path_str), enter()]),
    ]);
    assert_eq!(run(&mut screen, &home, "google-cloud").unwrap(), Done::Models(eva_model_vertex::GEMINI_CHOICES[0].into()), "{}", paper.text());
    let saved = std::fs::read_to_string(data.path().join("eva.toml")).unwrap();
    assert!(saved.contains("api_key_file ="), "{saved}");
    assert!(!saved.contains("demo-vertex-key"), "key copied into eva.toml:\n{saved}");
    let shown = paper.text();
    assert!(!shown.contains("demo-vertex-key") && !shown.contains("vertex key.txt") && !shown.contains("my keys"), "key or path leaked to screen:\n{shown}");
    #[cfg(unix)]
    assert!(shown.contains("0644"), "open mode warning missing:\n{shown}");
}

#[test]
fn google_cloud_login_takes_service_account_file_and_names_key_when_gcloud_missing() {
    // Missing gcloud says so and names API key as the other way.
    let (home, _here, _data) = at_home(Computer { programs: Mutex::default(), ..computer(&signed_out(None)) });
    let down = || press(KeyCode::Down);
    let (mut screen, paper) = Reader::sit((100, 30), vec![
        ("Google Cloud (Gemini)", vec![down(), enter()]),
    ]);
    assert_eq!(run(&mut screen, &home, "google-cloud").unwrap(), Done::Back, "{}", paper.text());
    assert!(paper.text().contains("API key"), "{}", paper.text());

    // With gcloud, rejects wrong JSON without leaking content and saves valid service_account JSON path.
    let (home, _here, data) = at_home(Computer { programs: Mutex::new(vec!["gcloud"]), ..computer(&signed_out(None)) });
    let bad = data.path().join("wrong.json");
    let bad_secret = "refresh-secret-do-not-show-999";
    std::fs::write(&bad, format!(r#"{{"type":"authorized_user","refresh_token":"{bad_secret}"}}"#)).unwrap();
    let good = data.path().join("my sa.json");
    let sa_secret = "sample-account-value-for-login-must-never-appear";
    std::fs::write(&good, format!(r#"{{"type":"service_account","project_id":"demo-sa-proj","private_key":"{sa_secret}"}}"#)).unwrap();
    let (mut screen, paper) = Reader::sit((100, 30), vec![
        ("Google Cloud (Gemini)", vec![down(), enter()]),
        ("Path to the Google service account JSON file:", vec![paste(&bad.to_string_lossy()), enter()]),
        ("service_account", vec![paste(&good.to_string_lossy()), enter()]),
    ]);

    assert_eq!(run(&mut screen, &home, "google-cloud").unwrap(), Done::Models(eva_model_vertex::GEMINI_CHOICES[0].into()), "{}", paper.text());
    let saved = std::fs::read_to_string(data.path().join("eva.toml")).unwrap();
    assert!(saved.contains("credentials_file =") && saved.contains("demo-sa-proj"), "{saved}");
    let shown = paper.text();
    assert!(
        !saved.contains(sa_secret)
            && !shown.contains(sa_secret)
            && !shown.contains(bad_secret)
            && !shown.contains("my sa.json")
            && !shown.contains("wrong.json"),
        "secret or path leaked:\n{shown}"
    );
}

#[test]
fn api_key_prompts_distinguish_literal_keys_from_mistyped_paths() {
    // Path classification catches tilde, Windows, quoted, relative, and extension paths, while
    // keeping literal Google API keys (including dotted AQ. express keys) as keys.
    for path in [
        "~/missing/vertex.key",
        "~missing_key",
        "\"missing_key_file\"",
        r"C:\Users\user\my keys\vertex.key",
        "C:missing_key",
        "./keys/my key.txt",
        "sa.json",
    ] {
        assert!(super::looks_like_file_path(path), "expected path: {path}");
    }
    for key in ["demo-vertex-key", "AIzaSyDemoNotAPath1234567890", "AQ.Ab8RN6DemoExpressKey12345"] {
        assert!(!super::looks_like_file_path(key), "expected literal key: {key}");
    }
    // Unrelated vendor raw keys (e.g. base64 with `/` or `id:secret`) are not treated as file paths.
    for key in [
        "AbCdEf012345/6789+wxyz==",
        "/AbCdEf012345+6789==",
        "tenant123/tok_456789",
        "a:secret_token_12345",
        "sk-ant-oat01-demo",
    ] {
        assert!(!super::looks_like_unambiguous_file_path(key), "expected vendor key: {key}");
    }
    for path in [
        "~/keys/openai.key",
        "/opt/keys/openai",
        r"C:\Users\user\keys\openai.key",
        "./keys/my key.txt",
        "sa.json",
    ] {
        assert!(super::looks_like_unambiguous_file_path(path), "expected unambiguous path: {path}");
    }

    // Mistyped paths at the Vertex key prompt never store a literal key or leak the path.
    let (home, here, data) = at_home(computer(&signed_out(None)));
    let (mut screen, paper) = Reader::sit((100, 30), vec![
        ("Paste your key of Vertex AI", vec![paste("~/no-such-dir/vertex key.txt"), enter()]),
        ("not found", vec![paste(r"C:\Users\user\missing\vertex.key"), enter()]),
        ("not found", vec![press(KeyCode::Esc)]),
    ]);
    assert_eq!(run(&mut screen, &home, "vertex").unwrap(), Done::Back);
    let shown = paper.text();
    assert!(!shown.contains("no-such-dir") && !shown.contains(r"C:\Users\user"), "{shown}");
    assert!(!data.path().join("eva.toml").exists());
    assert!(here.vault.get(VAULT_SERVICE, "lane:gemini").unwrap().is_none());

    // Non-Vertex API key prompt rejects a pasted path without sending it to the service.
    let (home, _here, data) = at_home(computer(&signed_out(None)));
    let (mut screen, paper) = Reader::sit((100, 30), vec![
        ("Paste your key", vec![paste("~/keys/openai.key"), enter()]),
        ("file path", vec![press(KeyCode::Esc)]),
    ]);
    assert_eq!(run(&mut screen, &home, "openai").unwrap(), Done::Back);
    assert!(!paper.text().contains("openai.key"), "{}", paper.text());
    assert!(!data.path().join("eva.toml").exists());
}

#[test]
fn a_key_of_vertex_ai_is_checked_before_it_is_kept() {
    let (home, here, data) = at_home(computer(&signed_out(None)));
    let (mut screen, paper) = Reader::sit((100, 30), vec![
        ("Paste your key of Vertex AI", vec![paste("wrong-vertex-key"), enter()]),
        ("Google does not take this key. Nothing was kept.", vec![paste("demo-vertex-key"), enter()]),
    ]);
    assert_eq!(run(&mut screen, &home, "vertex").unwrap(), Done::Models(eva_model_vertex::GEMINI_CHOICES[0].into()));
    assert!(!paper.text().contains("vertex-key") && !paper.text().contains("Which Gemini model?"), "{}", paper.text());
    let lanes = crate::front::models::lanes(data.path());
    let slot = match &lanes[0].key_spec.as_ref().unwrap().source {
        eva_doctor::LaneKeySource::Vault(slot) => slot.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(here.vault.get(VAULT_SERVICE, &slot).unwrap().as_deref(), Some("demo-vertex-key"));
}

#[test]
fn what_cannot_be_used_says_why() {
    let (home, _) = place(computer(&signed_out(None)));
    for (name, why) in [("zai-plan", "only in the programs that it names"), ("z.ai plan", "pay by use works")] {
        let (mut screen, paper) = Reader::sit((100, 30), vec![]);
        assert_eq!(run(&mut screen, &home, name).unwrap(), Done::Stay);
        assert!(paper.text().split_whitespace().collect::<Vec<_>>().join(" ").contains(why), "{}", paper.text());
    }
}

/// The ID of an account that Eva keeps apart.
const SECOND: &str = "vp_0123456789abcdef0123456789abcdef";

#[test]
fn every_account_of_a_plan_is_named() {
    let mut codex = signed_out(None);
    codex.account = json!({"type": "chatgpt", "email": "studio@example.com", "planType": "pro"});
    let (place, _, data) = at_home(computer(&codex));
    crate::front::accounts::tests::save_plan(data.path(), SECOND, "Personal", "ready");
    let down = vec![press(KeyCode::Down), press(KeyCode::Enter)];
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Choose a model of studio@example.com", down)]);
    assert_eq!(run(&mut screen, &place, "codex").unwrap(), Done::Models("Personal *".into()), "{}", paper.text());

    let names = |find: &dyn Fn(&str) -> Option<PathBuf>, signed: &dyn Fn(&str) -> bool| -> Vec<String> {
        crate::front::models::found_with(data.path(), &Default::default(), find, signed)
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    };
    let installed = |program: &str| (program == "codex").then(|| PathBuf::from("codex"));
    let missing = |_: &str| None;

    // Installed and signed in: both the default plan and the named account appear.
    let signed_in = names(&installed, &|account| account == "chatgpt" || account == SECOND);
    assert!(signed_in.iter().any(|name| name == "ChatGPT plan"), "{signed_in:?}");
    assert!(signed_in.iter().any(|name| name == "ChatGPT plan, Personal"), "{signed_in:?}");

    // Named account signed out: dropped from the list while the signed-in account stays.
    let only_default = names(&installed, &|account| account == "chatgpt");
    assert!(only_default.iter().any(|name| name == "ChatGPT plan"), "{only_default:?}");
    assert!(!only_default.iter().any(|name| name == "ChatGPT plan, Personal"), "{only_default:?}");

    // Neither installed nor injected: no Codex plan rows appear, and unit tests never inspect host Codex.
    let not_installed = names(&missing, &|_| true);
    assert!(!not_installed.iter().any(|name| name.starts_with("ChatGPT plan")), "{not_installed:?}");
    let default_found: Vec<String> = crate::front::models::found(data.path(), &Default::default())
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert!(!default_found.iter().any(|name| name == "ChatGPT plan, Personal"), "{default_found:?}");
}

/// Who has two plans keeps both. The second one gets a folder of its own from the running Eva.
#[cfg(feature = "full")]
#[test]
fn a_second_account_of_a_plan_leaves_the_first_one_signed_in() {
    for worked_out in [true, false] {
        let end = if worked_out { worked() } else { Some(json!({"loginId": "demo-login", "success": false, "error": "Access denied"})) };
        let mut codex = signed_out(end);
        codex.account = json!({"type": "chatgpt", "email": "studio@example.com", "planType": "pro"});
        let (mut place, _, data) = at_home(computer(&codex));
        eva_plugins::profiles::profile_dir(data.path(), SECOND, true).unwrap();
        let eva = Arc::new(Running(Mutex::default(), Value::Null));
        place.eva = Some(eva.clone());
        let steps = vec![("Add another account", vec![press(KeyCode::Down), press(KeyCode::Enter)]), ("What do you call the other account?", vec![paste("Personal"), enter()])];
        let (mut screen, paper) = Reader::sit((100, 30), steps);
        assert_eq!(run(&mut screen, &place, "codex").unwrap(), if worked_out { Done::Models("Personal *".into()) } else { Done::Stay }, "{}", paper.text());
        let sent: Vec<Value> = eva.0.lock().unwrap().iter().filter(|(_, path, _)| path.ends_with("agent-profiles")).map(|(_, _, body)| body["action"].clone()).collect();
        assert_eq!(sent.first(), Some(&json!("add")), "{sent:?}");
        assert_eq!(sent.last(), Some(&json!(if worked_out { "check" } else { "remove" })), "{sent:?}");
    }
}

#[cfg(feature = "full")]
/// A running Eva that writes down what she was asked to keep.
struct Running(Mutex<Vec<(String, String, Value)>>, Value);

#[cfg(feature = "full")]
impl crate::chat::api::ChatApi for Running {
    fn base_url(&self) -> String {
        "http://127.0.0.1:1".into()
    }
    fn send(&self, method: &str, path: &str, _: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), crate::chat::api::Refusal> {
        self.0.lock().unwrap().push((method.into(), path.into(), body.cloned().unwrap_or_default()));
        Ok((200, if path.ends_with("model-router") { self.1.clone() } else { json!({"ok": true, "id": "demo", "profile": {"id": SECOND, "ready": true}}) }))
    }
    fn stream(&self, _: &str, _: &[(&str, &str)], _: &Value) -> Result<crate::chat::api::Stream, crate::chat::api::Refusal> {
        Err(crate::chat::api::Refusal::lost("No chat.".into()))
    }
}

#[cfg(feature = "full")]
#[test]
fn signing_out_of_one_plan_leaves_the_other_one() {
    let mut codex = signed_out(None);
    codex.account = json!({"type": "chatgpt", "email": "studio@example.com", "planType": "pro"});
    let (mut place, _, data) = at_home(computer(&codex));
    crate::front::accounts::tests::save_plan(data.path(), SECOND, "Personal", "ready");
    let eva = Arc::new(Running(Mutex::default(), Value::Null));
    place.eva = Some(eva.clone());
    let steps = vec![("Sign out of which account?", vec![press(KeyCode::Down), enter()]), ("Sign out of Personal?", vec![enter()])];
    let (mut screen, paper) = Reader::sit((100, 30), steps);
    assert_eq!(out(&mut screen, &place, "chatgpt").unwrap(), Done::Models(String::new()));
    assert!(paper.text().contains("Signed out of Personal.") && codex.got("account/logout").is_empty(), "{}", paper.text());
    let sent: Vec<Value> = eva.0.lock().unwrap().iter().map(|(_, _, body)| json!([body["action"], body["id"]])).collect();
    assert_eq!(sent, [json!(["sign_out", SECOND]), json!(["remove", SECOND])]);
}

#[cfg(feature = "full")]
#[test]
fn the_running_eva_keeps_a_new_key_herself_and_her_first_model_stays() {
    for (known, name, first) in [(json!({"lanes": [], "shared_providers": []}), "OpenAI", true), (json!({"lanes": [{"id": "demo"}], "shared_providers": [{"label": "openai"}]}), "OpenAI 2", false)] {
        let (mut home, here, data) = at_home(computer(&signed_out(None)));
        let eva = Arc::new(Running(Mutex::default(), known));
        home.eva = Some(eva.clone());
        let (mut screen, _) = Reader::sit((100, 30), vec![("Paste your key", vec![paste("sk-proj-demo-0001"), enter()])]);
        assert_eq!(run(&mut screen, &home, "openai").unwrap(), Done::Models("openai *".into()));
        let sent = eva.0.lock().unwrap();
        let (_, path, body) = sent.last().unwrap();
        assert_eq!((path.as_str(), body["action"].as_str(), body["account"].as_str()), ("/api/local/model-menu", Some("refresh"), Some("shared:demo")));
        let (method, path, body) = &sent[sent.len() - 2];
        assert_eq!((method.as_str(), path.as_str()), ("POST", "/api/local/model-router/provider"));
        assert_eq!((body["label"].as_str(), body["provider"].as_str(), body["set_default"].as_bool()), (Some(name), Some("openai_api"), Some(first)));
        assert!(!data.path().join("eva.toml").exists() && here.asked.lock().unwrap().len() == 1);
    }
}

#[test]
fn without_a_key_store_the_person_hears_it_first_and_a_file_can_keep_the_key() {
    for yes in [true, false] {
        let (place, here, data) = at_home(Computer { far: true, no_store: true, ..computer(&signed_out(None)) });
        let key = if yes { KeyCode::Enter } else { KeyCode::Esc };
        let mut steps = vec![("Sign in in the browser", vec![enter()]), ("No key store opens here", vec![press(key)])];
        if yes {
            steps.push(("Paste the code", vec![paste("demo-code"), enter()]));
        }
        let (mut screen, paper) = Reader::sit((100, 30), steps);
        let done = run(&mut screen, &place, "openrouter").unwrap();
        assert_eq!(done, if yes { Done::Models("openrouter/auto".into()) } else { Done::Back }, "{}", paper.text());
        let file = data.path().join(eva_plugins::FILE_VAULT_NAME);
        assert_eq!((file.exists(), data.path().join("eva.toml").exists()), (yes, yes));
        // The path of a temporary folder can be long, so the line can break anywhere.
        let said = paper.text().split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(said.contains("a file for you alone"), yes, "{said}");
        if yes {
            #[cfg(unix)]
            assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);
            let lanes = crate::front::models::lanes(data.path());
            let Some(eva_doctor::LaneKeySource::Vault(slot)) = lanes[0].key_spec.as_ref().map(|spec| &spec.source) else { panic!("{lanes:?}") };
            assert_eq!(here.vault(data.path()).get(VAULT_SERVICE, slot).unwrap().as_deref(), Some("sk-or-demo-from-page"));
        }
    }
}

#[test]
fn a_new_key_leaves_the_model_that_answers_alone_and_the_list_shows_the_others() {
    let (mut place, _, data) = at_home(Computer { far: true, ..computer(&signed_out(None)) });
    place.answers = Some("Demo 32B".into());
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Sign in in the browser", vec![enter()]), ("Paste the code", vec![paste("demo-code"), enter()])]);
    assert_eq!(run(&mut screen, &place, "openrouter").unwrap(), Done::Models("openrouter *".into()));
    assert!(paper.text().contains("Demo 32B still answers."), "{}", paper.text());

    // The list has every model of the service that can chat, and Esc changes nothing.
    let esc = vec![("openrouter.ai", vec![press(KeyCode::Esc)])];
    let (mut screen, paper) = Reader::sit((100, 30), esc);
    assert_eq!(crate::front::models::choose(&mut screen, data.path(), None, "Models", "openrouter *").unwrap(), None);
    let seen = paper.text();
    assert!(seen.contains("large") && seen.contains("auto") && !seen.contains("embed"), "{seen}");
    let (mut screen, _) = Reader::sit((100, 30), vec![]);
    let chosen = crate::front::models::choose(&mut screen, data.path(), None, "Models", "demo/large").unwrap().unwrap();
    assert_eq!((chosen.lane.as_str(), chosen.model.as_str()), ("openrouter", "demo/large"));
    assert!(place.here.vault(data.path()).has(VAULT_SERVICE, "lane:nobody").is_ok());
}

#[test]
fn esc_ends_the_check_of_a_key_at_once_and_nothing_is_kept() {
    let mut slow = computer(&signed_out(None));
    slow.slow = Duration::from_secs(8);
    let (place, _, data) = at_home(slow);
    let since = std::time::Instant::now();
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Paste your key", vec![paste("sk-proj-demo-0001"), enter()]), ("Esc leaves", vec![press(KeyCode::Esc)])]);
    assert_eq!(run(&mut screen, &place, "openai").unwrap(), Done::Stay);
    assert!(since.elapsed() < Duration::from_secs(6) && paper.text().contains("Nothing was kept."), "{}", paper.text());
    assert!(!data.path().join("eva.toml").exists());
}

#[test]
fn a_no_on_the_page_ends_the_waiting_and_a_slow_visitor_keeps_nobody() {
    let (place, here, data) = at_home(computer(&signed_out(None)));
    let person = std::thread::spawn(move || loop {
        if let Some(page) = here.opened.as_ref().unwrap().lock().unwrap().first() {
            let page = url::Url::parse(page).unwrap();
            let back = url::Url::parse(&page.query_pairs().find(|(key, _)| key == "callback_url").unwrap().1).unwrap();
            // Somebody who connects and says nothing.
            let silent = std::net::TcpStream::connect(("127.0.0.1", back.port().unwrap())).unwrap();
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", back.port().unwrap())).unwrap();
            write!(stream, "GET {}?error=access_denied HTTP/1.1\r\nHost: localhost:{}\r\n\r\n", back.path(), back.port().unwrap()).unwrap();
            let mut answer = String::new();
            let _ = stream.read_to_string(&mut answer);
            drop(silent);
            return answer;
        }
        std::thread::sleep(Duration::from_millis(5));
    });
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Sign in in the browser", vec![enter()])]);
    assert_eq!(run(&mut screen, &place, "openrouter").unwrap(), Done::Stay);
    assert!(person.join().unwrap().contains("Nothing was changed."));
    assert!(paper.text().contains("you said no") && !data.path().join("eva.toml").exists(), "{}", paper.text());
}

#[test]
fn signing_out_without_a_name_shows_only_what_is_there() {
    let (place, _, data) = at_home(computer(&signed_out(None)));
    let (mut screen, paper) = Reader::sit((100, 30), vec![]);
    assert_eq!(out(&mut screen, &place, "").unwrap(), Done::Stay);
    assert!(paper.text().contains("Nobody is signed in here"), "{}", paper.text());

    let (mut screen, _) = Reader::sit((100, 30), vec![("Paste your key", vec![paste("sk-proj-demo-0001"), enter()])]);
    run(&mut screen, &place, "openai").unwrap();
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Sign out of", vec![enter()]), ("Take away the key of OpenAI", vec![enter()])]);
    assert_eq!(out(&mut screen, &place, "").unwrap(), Done::Stay);
    assert!(!paper.text().contains("ChatGPT") && crate::front::models::lanes(data.path()).is_empty(), "{}", paper.text());
}

#[test]
fn a_key_in_a_variable_is_not_said_to_be_gone() {
    let (place, _, data) = at_home(computer(&signed_out(None)));
    let config = data.path().join("eva.toml");
    crate::lanes_cmd::add_lane_to_config(&config, "work", "https://api.openai.com/v1", "demo-large", crate::lanes_cmd::AddKeySource::Env("DEMO_OPENAI_KEY")).unwrap();
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Take away the key of OpenAI", vec![enter()])]);
    assert_eq!(out(&mut screen, &place, "openai").unwrap(), Done::Stay);
    let seen = paper.text();
    assert!(seen.contains("DEMO_OPENAI_KEY") && !seen.contains("is gone from this computer"), "{seen}");
}

#[test]
fn a_program_without_an_installer_command_shows_the_page_of_its_vendor() {
    let (home, _, _data) = at_home(Computer { programs: Mutex::default(), ..computer(&signed_out(None)) });
    let program = Program { install: eva_plugins::sign_ins::Install { unix: "", windows: "", page: "https://example.com/install" }, ..eva_plugins::sign_ins::GCLOUD };
    let (mut screen, paper) = Reader::sit((100, 30), vec![]);
    assert!(!super::install::there(&mut screen, &home, "Google Cloud", &program).unwrap());
    assert!(paper.text().contains("https://example.com/install") && !paper.text().contains("Install it now?"), "{}", paper.text());
}

/// OpenAI for a test: made up, on this computer, and used by nothing but this data folder.
fn made_up_openai(data: &Path) -> provider::Provider {
    use eva_turns::plan::{self, sign_in::Folder};
    let openai = provider::Provider::start(provider::FakeClock::new(1_800_000_000));
    openai.cfg(|state| state.models = json!({"models": [{"slug": "gpt-demo", "display_name": "GPT Demo", "visibility": "list"}]}));
    plan::use_accounts(data, openai.accounts(Folder::new(data.join(plan::sign_in::FOLDER))));
    openai
}

#[test]
fn chatgpt_is_one_row_with_evas_own_sign_in_first_and_codex_second() {
    let (home, here, data) = at_home(Computer { person: Some("oaiapp_login"), ..computer(&signed_out(None)) });
    let _openai = made_up_openai(data.path());
    let (mut screen, paper) = Reader::sit((100, 30), vec![("How do you want to sign in to ChatGPT?", vec![enter()])]);
    assert_eq!(run(&mut screen, &home, "chatgpt").unwrap(), Done::Models("person@example.com *".into()), "{}", paper.text());
    let seen = paper.text();
    assert!(seen.contains("1 Sign in with your browser") && seen.contains("2 Through Codex"), "{seen}");
    assert!(seen.contains("person@example.com. Using ChatGPT plan.") && !seen.contains("secret"), "{seen}");
    assert_eq!(here.opened.as_ref().unwrap().lock().unwrap().len(), 1);
    assert_eq!(super::chatgpt::state(&home), State::Ready("signed in".into()));

    // The model list has the plan, and says which way it goes.
    let found: Vec<(String, String)> = crate::front::models::found(data.path(), &Default::default());
    assert!(found.iter().any(|(name, place)| name == "ChatGPT plan, person@example.com" && place.contains("Eva's own sign-in")), "{found:?}");

    // Both ways can be there side by side, and each is left by itself.
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Choose a model of person@example.com", vec![enter()])]);
    assert_eq!(run(&mut screen, &home, "chatgpt").unwrap(), Done::Models("person@example.com *".into()));
    assert!(paper.text().contains("Add another account") && paper.text().contains("Through Codex"));
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Only Eva is signed out", vec![enter()])]);
    assert_eq!(out(&mut screen, &home, "chatgpt").unwrap(), Done::Stay, "{}", paper.text());
    assert_eq!(super::chatgpt::state(&home), State::Open("sign in".into()));
}

#[test]
fn over_ssh_codex_with_its_code_comes_first_and_the_browser_says_what_it_needs() {
    let (home, here, data) = at_home(Computer { far: true, patience: Duration::from_millis(60), ..computer(&signed_out(worked())) });
    let _openai = made_up_openai(data.path());
    let (mut screen, paper) = Reader::sit((100, 30), vec![("How do you want to sign in", vec![enter()])]);
    assert_eq!(run(&mut screen, &home, "chatgpt").unwrap(), Done::Models("chatgpt".into()));
    assert!(paper.text().contains("1 Through Codex") && paper.text().contains("ABCD-1234"), "{}", paper.text());

    let (home, _, data) = at_home(Computer { far: true, patience: Duration::from_millis(60), ..computer(&signed_out(None)) });
    let _openai = made_up_openai(data.path());
    let (mut screen, paper) = Reader::sit((100, 30), vec![("How do you want to sign in", vec![press(KeyCode::Down), enter()])]);
    assert_eq!(run(&mut screen, &home, "chatgpt").unwrap(), Done::Stay);
    let seen = paper.text();
    assert!(seen.contains("ssh -L") && seen.contains("login chatgpt code"), "{seen}");
    assert!(here.opened.as_ref().unwrap().lock().unwrap().is_empty());
    assert_eq!(super::chatgpt::state(&home), State::Open("sign in".into()));
}

#[test]
fn every_program_signs_in_by_itself_and_eva_claims_nothing_that_it_did_not_say() {
    let with = |program: &'static str| Computer { programs: Mutex::new(vec![program]), signed: Mutex::new(None), ..computer(&signed_out(None)) };
    for (name, program, args, inside) in [
        ("copilot", "copilot", "login", ""), ("grok", "grok", "login", ""), ("cursor", "cursor-agent", "login", ""), ("kimi", "kimi", "login", ""),
        ("qwen", "qwen", "", "/auth"), ("opencode", "opencode", "auth login", ""), ("goose", "goose", "configure", ""), ("gemini-cli", "gemini", "", "/auth"),
    ] {
        let (home, here, _data) = at_home(with(program));
        let (mut screen, paper) = Reader::sit_and_lend((100, 30), vec![("Are you signed in there?", vec![press(KeyCode::Down), enter()])]);
        let done = run(&mut screen, &home, name).unwrap();
        assert!(matches!(done, Done::Through(one) if one.id == name), "{name}: {}", paper.text());
        assert_eq!(*here.ran.lock().unwrap(), [format!("{program} {args}")]);
        let seen = paper.text();
        assert!(!seen.contains("is signed in."), "{seen}");
        assert_eq!(seen.contains("Type /auth in it"), !inside.is_empty(), "{seen}");
        // Whoever is signed in there already takes it at once, and nothing is started.
        let (home, here, _data) = at_home(with(program));
        let (mut screen, _) = Reader::sit_and_lend((100, 30), vec![("Are you signed in there?", vec![enter()])]);
        assert!(matches!(run(&mut screen, &home, name).unwrap(), Done::Through(_)));
        assert!(here.ran.lock().unwrap().is_empty());
    }
    // A missing one comes with its vendor's command after a yes.
    let (home, here, _data) = at_home(Computer { installs: true, ..with("codex") });
    let (mut screen, paper) = Reader::sit_and_lend((100, 30), vec![("Install it now?", vec![enter()])]);
    assert!(matches!(run(&mut screen, &home, "cursor").unwrap(), Done::Through(_)), "{}", paper.text());
    assert_eq!(*here.ran.lock().unwrap(), ["cursor-agent login"]);
    // Without npm a command of npm would only fail.
    let (home, _, _data) = at_home(Computer { installs: true, ..with("codex") });
    let (mut screen, paper) = Reader::sit_and_lend((100, 30), vec![]);
    assert_eq!(run(&mut screen, &home, "qwen").unwrap(), Done::Stay);
    assert!(paper.text().contains("Install Node.js first"), "{}", paper.text());
}

#[test]
fn a_plan_with_a_condition_says_it_before_the_key_is_asked() {
    let (home, here, _data) = at_home(Computer { services: vec![(eva_plugins::sign_ins::QWEN_CODING.address, "sk-sp-demo-0001", vec!["demo-coder"])], ..computer(&signed_out(None)) });
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Paste your key", vec![paste("sk-sp-demo-0001"), enter()])]);
    assert_eq!(run(&mut screen, &home, "qwen-coding").unwrap(), Done::Models("qwen coding plan *".into()), "{}", paper.text());
    let found: Vec<(String, String)> = crate::front::models::found(home.data.as_path(), &Default::default());
    assert!(found.iter().any(|(name, _)| name.contains("demo-coder")), "{found:?}");
    let seen = paper.text().split_whitespace().collect::<Vec<_>>().join(" ");
    let (note, asks) = (seen.find("Eva is not among them").unwrap(), seen.find("Paste your key").unwrap());
    assert!(note < asks && seen.matches("Eva is not among them").count() == 1, "{seen}");
    assert_eq!(here.asked.lock().unwrap().len(), 1);
    // The same key without a name goes to nobody by itself.
    let (mut screen, _) = Reader::sit((100, 30), vec![("Paste your key", vec![paste("sk-sp-demo-0001"), enter()]), ("Whose key is it?", vec![press(KeyCode::Esc)])]);
    assert_eq!(run(&mut screen, &home, "key").unwrap(), Done::Back);
    assert_eq!(here.asked.lock().unwrap().len(), 1);
}

#[test]
fn a_service_that_nobody_listed_is_used_by_its_address() {
    let own = || Computer { services: vec![("https://api.example.com/v1", "demo-key-0001", vec!["demo-one"]), ("https://open.example.com/v1", "", vec!["demo-open"])], ..computer(&signed_out(None)) };
    let (home, here, data) = at_home(own());
    let (mut screen, paper) = Reader::sit((100, 30), vec![
        ("Address of the service", vec![paste("sk-proj-demo-0001"), enter()]),
        ("The address comes first", vec![paste("api.example.com/v1/chat/completions"), enter()]),
        ("Paste your key of api.example.com", vec![paste("demo-key-0001"), enter()]),
    ]);
    assert_eq!(run(&mut screen, &home, "address").unwrap(), Done::Models("api.example.com *".into()), "{}", paper.text());
    assert!(!paper.text().contains("demo-key-0001"), "{}", paper.text());
    let asked = here.asked.lock().unwrap().clone();
    assert_eq!(asked, [("https://api.example.com/v1".to_string(), String::new()), ("https://api.example.com/v1".to_string(), "demo-key-0001".to_string())]);
    assert_eq!(super::address::there(&home), ["https://api.example.com/v1"]);
    let (mut screen, _) = Reader::sit((100, 30), vec![("Take away the key of api.example.com", vec![enter()])]);
    assert_eq!(out(&mut screen, &home, "address").unwrap(), Done::Stay);
    assert!(super::address::there(&home).is_empty() && crate::front::models::lanes(data.path()).is_empty());

    // One that needs no key, by its bare name.
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Address of the service", vec![paste("open.example.com"), enter()]), ("shows its models without a key", vec![press(KeyCode::Down), enter()])]);
    assert_eq!(run(&mut screen, &home, "address").unwrap(), Done::Models("open.example.com *".into()), "{}", paper.text());
    assert!(crate::front::models::lanes(data.path())[0].key_spec.is_none());

    // A plan that its provider keeps for other programs is no address either.
    let (mut screen, paper) = Reader::sit((100, 30), vec![("Address of the service", vec![paste("https://api.z.ai/api/coding/paas/v4"), enter()])]);
    assert_eq!(run(&mut screen, &home, "address").unwrap(), Done::Stay);
    assert!(paper.text().contains("only in the programs that it names"), "{}", paper.text());
    assert!(here.asked.lock().unwrap().iter().all(|(address, _)| !address.contains("z.ai")));
}

#[test]
fn local_browser_signin_shows_clickable_label_and_u_reveals_full_link() {
    let url = "https://auth.openai.com/oauth/authorize?state=demo";

    // Codex local browser sign-in on a link-capable terminal: short clickable label, no visible URL flood.
    let codex = signed_out(worked());
    let (home, here) = place(computer(&codex));
    let (mut screen, paper) = Reader::sit((100, 30), vec![]);
    screen.set_paint(Paint::basic(true).with_links(true));
    screen.set_motion(Motion::Full);
    assert_eq!(run(&mut screen, &home, "codex").unwrap(), Done::Models("chatgpt".into()));
    assert_eq!(*here.opened.as_ref().unwrap().lock().unwrap(), [url]);
    let mut term = Term::new(100, 30);
    term.feed(paper.text().as_bytes());
    let visible = term.all().join("\n");
    assert!(visible.contains("OpenAI sign-in page") && !visible.contains(url), "{visible}");
    assert!(term.told().iter().any(|osc| osc == &format!("8;;{url}")), "{:?}", term.told());

    // Pressing U during the wait prints the complete address on a line of its own; Esc still cancels.
    let codex = signed_out(None);
    let (home, _) = place(computer(&codex));
    let steps = vec![
        ("Finish sign-in in your browser · U show full link · Esc cancel", vec![key('U')]),
        ("Finish sign-in in your browser · Esc cancel", vec![press(KeyCode::Esc)]),
    ];
    let (mut screen, paper) = Reader::sit((100, 30), steps);
    screen.set_paint(Paint::basic(true).with_links(true));
    screen.set_motion(Motion::Full);
    assert_eq!(run(&mut screen, &home, "codex").unwrap(), Done::Stay);
    let mut term = Term::new(100, 30);
    term.feed(paper.text().as_bytes());
    let rows = term.all();
    assert!(rows.iter().any(|row| row == "OpenAI sign-in page"), "{rows:?}");
    assert!(rows.iter().any(|row| row == url), "full URL should print on its own line after U: {rows:?}");
    assert!(rows.join("\n").contains("The sign-in was stopped. Nothing was changed."), "{rows:?}");

    // Pasting "u" during the wait does not reveal the full URL and keeps the pasted text.
    let codex = signed_out(None);
    let (home, _) = place(computer(&codex));
    let steps = vec![("Finish sign-in in your browser · U show full link · Esc cancel", vec![paste("u"), press(KeyCode::Esc)])];
    let (mut screen, paper) = Reader::sit((100, 30), steps);
    screen.set_paint(Paint::basic(true).with_links(true));
    screen.set_motion(Motion::Full);
    assert_eq!(run(&mut screen, &home, "codex").unwrap(), Done::Stay);
    let mut term = Term::new(100, 30);
    term.feed(paper.text().as_bytes());
    assert!(!term.all().join("\n").contains(url), "paste must not trigger U reveal: {:?}", term.all());
    assert_eq!(screen.editor().text(), "u");

    // Timeout is preserved in compact mode.
    let codex = signed_out(None);
    let (late, _) = place(Computer { patience: Duration::from_millis(60), ..computer(&codex) });
    let (mut screen, paper) = Reader::sit((100, 30), vec![]);
    screen.set_paint(Paint::basic(true).with_links(true));
    screen.set_motion(Motion::Full);
    assert_eq!(run(&mut screen, &late, "codex").unwrap(), Done::Stay);
    assert!(paper.text().contains("Nobody confirmed the sign-in in time."), "{}", paper.text());

    // Eva's own ChatGPT browser sign-in on a link-capable terminal also uses the short clickable label.
    let (home, here, data) = at_home(Computer { person: Some("oaiapp_login"), ..computer(&signed_out(None)) });
    let _openai = made_up_openai(data.path());
    let (mut screen, paper) = Reader::sit((100, 30), vec![("How do you want to sign in to ChatGPT?", vec![enter()])]);
    screen.set_paint(Paint::basic(true).with_links(true));
    screen.set_motion(Motion::Full);
    assert_eq!(run(&mut screen, &home, "chatgpt").unwrap(), Done::Models("person@example.com *".into()), "{}", paper.text());
    let opened = here.opened.as_ref().unwrap().lock().unwrap().clone();
    assert_eq!(opened.len(), 1);
    let mut term = Term::new(100, 30);
    term.feed(paper.text().as_bytes());
    let visible = term.all().join("\n");
    assert!(visible.contains("OpenAI sign-in page") && !visible.contains("/api/accounts/authorize"), "{visible}");
    assert!(term.told().iter().any(|osc| osc == &format!("8;;{}", opened[0])), "{:?}", term.told());
}

#[test]
fn signin_falls_back_to_full_address_for_no_color_words_unsupported_ssh_and_failed_open() {
    let url = "https://auth.openai.com/oauth/authorize?state=demo";
    let no_color = Paint::new(Paint::PLAIN.theme(), Depth::None, Signs::Full).with_links(true);
    let unsupported = Paint::basic(true);

    for (name, paint, motion) in [
        ("NO_COLOR", no_color, Motion::Full),
        ("words", Paint::basic(true).with_links(true), Motion::Words),
        ("unsupported", unsupported, Motion::Full),
        ("plain", Paint::PLAIN, Motion::Full),
    ] {
        let codex = signed_out(worked());
        let (home, _) = place(computer(&codex));
        let (mut screen, paper) = Reader::sit((100, 30), vec![]);
        screen.set_paint(paint);
        screen.set_motion(motion);
        assert_eq!(run(&mut screen, &home, "codex").unwrap(), Done::Models("chatgpt".into()), "{name}");
        let raw = paper.text();
        assert!(raw.contains(url), "{name} should print full fallback address immediately: {raw}");
        assert!(!raw.contains("\x1b]8;;"), "{name} must not emit OSC 8: {raw:?}");
        assert!(!raw.contains("U show full link"), "{name} must not use compact wait: {raw}");
    }

    // Failed browser open and SSH for Eva's own sign-in always print the full fallback address immediately.
    for (far, opened) in [(false, None), (true, Some(Mutex::default()))] {
        let (home, _, data) = at_home(Computer { far, opened, patience: Duration::from_millis(60), ..computer(&signed_out(None)) });
        let _openai = made_up_openai(data.path());
        let first = if far { vec![press(KeyCode::Down), enter()] } else { vec![enter()] };
        let (mut screen, paper) = Reader::sit((100, 30), vec![("How do you want to sign in", first)]);
        screen.set_paint(Paint::basic(true).with_links(true));
        screen.set_motion(Motion::Full);
        assert_eq!(run(&mut screen, &home, "chatgpt").unwrap(), Done::Stay);
        let mut term = Term::new(100, 30);
        term.feed(paper.text().as_bytes());
        let visible = term.all().join(" ");
        assert!(visible.contains("/api/accounts/authorize") && visible.contains("ssh -L"), "far={far}: {visible}");
        assert!(!visible.contains("U show full link"), "far={far}: {visible}");
    }
}

#[test]
fn unsafe_signin_urls_never_emit_hidden_osc8_links() {
    for bad in [
        "https://auth.example.com/oauth/authorize?state=demo\x1b]52;c;ZGF0YQ==\x07",
        "https://auth.example.com/oauth/authorize?state=demo\u{009c}injected",
        "https://auth.example.com/oauth/authorize?state=demo\nspoof",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "mailto:person@example.com",
        "https://user:secret@auth.example.com/oauth/authorize",
        "http://127.0.0.1:4310/app/#pair=0123",
    ] {
        assert!(!super::chatgpt::safe_sign_in_url(bad), "should reject {bad:?}");

        let (home, _) = place(computer(&signed_out(None)));
        let steps = vec![
            ("Finish sign-in in your browser · U show full link · Esc cancel", vec![key('u')]),
            ("Finish sign-in in your browser · Esc cancel", vec![press(KeyCode::Esc)]),
        ];
        let (mut screen, paper) = Reader::sit((100, 30), steps);
        screen.set_paint(Paint::basic(true).with_links(true));
        screen.set_motion(Motion::Full);
        let stopped = super::chatgpt::wait_for_browser(&mut screen, &home, true, bad, None, |stop| {
            let since = std::time::Instant::now();
            while !stop.load(std::sync::atomic::Ordering::SeqCst) && since.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            stop.load(std::sync::atomic::Ordering::SeqCst)
        })
        .unwrap();
        assert_eq!(stopped, Some(true));
        let raw = paper.text();
        assert!(!raw.contains(bad), "invalid address must stay out of the transcript");
        assert!(!raw.contains("\x1b]8;;"), "unsafe URL must never emit OSC 8 ({bad:?}): {raw:?}");
        assert!(!raw.contains("\x1b]52;"), "unsafe URL must never inject terminal escapes ({bad:?}): {raw:?}");
        assert!(!raw.contains("OpenAI sign-in page"), "unsafe URL must not emit fake clickable label ({bad:?}): {raw:?}");
    }
}

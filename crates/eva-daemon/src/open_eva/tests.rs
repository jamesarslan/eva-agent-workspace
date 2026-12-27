use super::door::State as DoorState;
use super::*;
use crate::tests::{offline_state, state_with_token};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

const BOX: &str = "demo@192.0.2.10";
const TOKEN: &str = "demo-sign-in-of-the-other-eva-0123";

// All doors use the same few ports. While a test checks that one is closed or restores it,
// another test must not open a different door on the newly free port.
static DOOR_PORTS: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

/// The Eva on the other computer, and a stand-in for ssh that can break and can hang.
struct Fake {
    home: PathBuf,
    there: Mutex<AppState>,
    port: u16,
    runtime: tokio::runtime::Handle,
    ssh: Mutex<Option<(u16, JoinHandle<()>)>>,
    started: AtomicUsize,
    /// The network is gone and nobody has noticed: connections stay open and nothing arrives.
    hangs: Arc<AtomicBool>,
    away: AtomicBool,
    problem: Mutex<Option<Problem>>,
    answer: Mutex<Option<Value>>,
}

impl Fake {
    fn break_ssh(&self) {
        if let Some((_, ssh)) = self.ssh.lock().unwrap().take() {
            ssh.abort();
        }
    }
    fn started(&self) -> usize {
        self.started.load(Ordering::SeqCst)
    }
}

/// What `ssh -L` does. Its connections end with it.
async fn forward(listener: TcpListener, to: u16, hangs: Arc<AtomicBool>) {
    let mut open = tokio::task::JoinSet::new();
    while let Ok((mut near, _)) = listener.accept().await {
        let hangs = Arc::clone(&hangs);
        open.spawn(async move {
            if hangs.load(Ordering::SeqCst) {
                return std::future::pending().await;
            }
            // Windows tries a port where nobody listens for two seconds. ssh there does too, and the
            // patience of a real door is longer than that.
            let far = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, to));
            let Ok(Ok(mut far)) = tokio::time::timeout(Duration::from_millis(300), far).await else { return };
            let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
        });
    }
}

impl Way for Fake {
    fn open(&self, target: &str, there: u16, _near: u16) -> Result<u16, MachineError> {
        assert_eq!((target, there), (BOX, self.port));
        if self.away.load(Ordering::SeqCst) {
            return Err(MachineError::Message("no answer".into()));
        }
        let mut ssh = self.ssh.lock().unwrap();
        if let Some((near, _)) = ssh.as_ref() {
            return Ok(*near);
        }
        let listener = self.runtime.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let near = listener.local_addr().unwrap().port();
        self.started.fetch_add(1, Ordering::SeqCst);
        *ssh = Some((near, self.runtime.spawn(forward(listener, there, Arc::clone(&self.hangs)))));
        Ok(near)
    }
    fn holds(&self, _: &str, near: u16) -> bool {
        self.ssh.lock().unwrap().as_ref().is_some_and(|(port, _)| *port == near)
    }
    fn close(&self, _: &str) {
        self.break_ssh();
    }
    fn doors(&self) -> Vec<(String, Door)> {
        machines(&self.home).eva_doors()
    }
    fn keep(&self, target: &str, door: Door) -> Result<(), MachineError> {
        machines(&self.home).set_eva_door(target, door)
    }
    fn saved(&self, target: &str) -> bool {
        machines(&self.home).labels().contains_key(target)
    }
    fn ask(&self, target: &str) -> Result<Value, Problem> {
        assert_eq!(target, BOX);
        if let Some(problem) = *self.problem.lock().unwrap() {
            return Err(problem);
        }
        Ok(self.answer.lock().unwrap().clone().unwrap_or_else(|| there::answer(&self.there.lock().unwrap())))
    }
    fn start(&self, _: &str) -> Result<bool, Problem> {
        Ok(self.problem.lock().unwrap().take().is_some())
    }
}

struct Two {
    _dirs: [tempfile::TempDir; 2],
    here: AppState,
    base: String,
    fake: Arc<Fake>,
    other: JoinHandle<()>,
}

async fn serve(st: &mut AppState, router: impl FnOnce(AppState) -> Router) -> (u16, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    Arc::make_mut(&mut st.cfg).server.bind = address.to_string();
    let app = router(st.clone()).into_make_service_with_connect_info::<SocketAddr>();
    (address.port(), tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }))
}

async fn two() -> Two {
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let mut there = state_with_token(dirs[0].path(), TOKEN);
    let (port, other) = serve(&mut there, crate::build_router).await;
    let mut here = offline_state(dirs[1].path());
    let home = here.db.data_dir();
    machines(&home).save("gpu-box", BOX).unwrap();
    let fake = Arc::new(Fake {
        home, there: Mutex::new(there), port, runtime: tokio::runtime::Handle::current(), ssh: Mutex::default(),
        started: AtomicUsize::new(0), hangs: Arc::default(), away: AtomicBool::new(false), problem: Mutex::default(), answer: Mutex::default(),
    });
    let way = Arc::clone(&fake) as Arc<dyn Way>;
    let (own, _) = serve(&mut here, |st| router(st, way)).await;
    Two { _dirs: dirs, here, base: format!("http://127.0.0.1:{own}"), fake, other }
}

type Said = (u16, Value);

async fn send(request: ureq::Request, body: Option<Value>) -> Result<Said, String> {
    let sent = move || match body.map_or_else(|| request.clone().call(), |body| request.clone().send_json(body)) {
        Ok(r) | Err(ureq::Error::Status(_, r)) => Ok((r.status(), r.into_json().unwrap_or(Value::Null))),
        Err(e) => Err(e.to_string()),
    };
    tokio::task::spawn_blocking(sent).await.unwrap()
}

/// A request with a connection of its own, as after a break.
fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_secs(60)).max_idle_connections(0).build()
}

impl Two {
    /// As the page of this Eva sends it.
    fn page(&self, path: &str) -> ureq::Request {
        agent().post(&format!("{}{path}", self.base)).set("Origin", &self.base).set("Sec-Fetch-Site", "same-origin")
    }
    async fn press(&self, path: &str) -> Said {
        send(self.page(path), Some(json!({"name": "gpu-box"}))).await.unwrap()
    }
    /// Open it. Gives the address of the door and the code.
    async fn open(&self) -> (String, String) {
        let (status, opened) = self.press("/api/local/open-eva").await;
        assert_eq!(status, 200, "{opened}");
        let url = opened["url"].as_str().unwrap();
        let (address, rest) = url.split_once("/app/#pair=").unwrap();
        (address.into(), rest.split('&').next().unwrap().into())
    }
    async fn state(&self) -> Value {
        let list = agent().get(&format!("{}/api/local/open-eva", self.base));
        send(list, None).await.unwrap().1["computers"][0]["door"].clone()
    }
    async fn becomes(&self, state: &str) {
        for _ in 0..100 {
            if self.state().await == state {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("still {}", self.state().await);
    }
}

/// Whether nobody listens at this address any more. Windows tries a closed port for two seconds, and
/// by then another test can have it. An open one answers at once.
async fn closed(address: &str) -> bool {
    let port = address.rsplit(':').next().unwrap().parse().unwrap();
    let there = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    tokio::task::spawn_blocking(move || TcpStream::connect_timeout(&there, Duration::from_millis(300)).is_err()).await.unwrap()
}

fn health(address: &str) -> ureq::Request {
    agent().get(&format!("{address}/api/health"))
}

fn audit(st: &AppState) -> String {
    let c = st.db.open_conn().unwrap();
    let mut q = c.prepare("SELECT actor || ' ' || action || ' ' || detail FROM audit_log ORDER BY id").unwrap();
    let rows = q.query_map([], |r| r.get::<_, String>(0)).unwrap();
    rows.map(Result::unwrap).collect::<Vec<_>>().join("\n")
}

#[tokio::test(flavor = "multi_thread")]
async fn one_press_opens_the_other_eva_and_its_sign_in_goes_to_that_page_alone() {
    let _ports = DOOR_PORTS.read().await;
    let two = two().await;
    let (status, opened) = two.press("/api/local/open-eva").await;
    assert_eq!((status, &opened["name"]), (200, &json!("gpu-box")), "{opened}");
    let url = opened["url"].as_str().unwrap().to_string();
    let port: u16 = url.strip_prefix("http://127.0.0.1:").unwrap().split('/').next().unwrap().parse().unwrap();
    assert!(PORTS.contains(&port) && url.contains("/app/#pair=") && url.contains("&at=gpu-box&home="), "{url}");
    assert!(!opened.to_string().contains(TOKEN));

    let address = format!("http://127.0.0.1:{port}");
    let code = url.split("#pair=").nth(1).unwrap().split('&').next().unwrap().to_string();
    let claim = || agent().post(&format!("{address}/api/pair/claim"));
    let (status, paired) = send(claim(), Some(json!({"code": code, "device_name": "Browser"}))).await.unwrap();
    assert_eq!((status, &paired["token"]), (200, &json!(TOKEN)));
    assert_eq!(send(claim(), Some(json!({"code": code}))).await.unwrap().0, 410, "it works once");
    let overview = agent().get(&format!("{address}/api/overview"));
    assert_eq!(send(overview.clone(), None).await.unwrap().0, 401);
    assert_eq!(send(overview.set("Authorization", &format!("Bearer {TOKEN}")), None).await.unwrap().0, 200);

    // Both logs name the visit, and neither holds the code or the sign-in.
    let logs = [audit(&two.here), audit(&two.fake.there.lock().unwrap())];
    assert!(logs[0].contains("other_eva_opened computer=gpu-box"), "{}", logs[0]);
    assert!(logs[1].contains("another-eva asked_to_open") && logs[1].contains("another-eva opened_from_another_computer device=Browser"), "{}", logs[1]);
    assert!(logs.iter().all(|log| !log.contains(&code) && !log.contains(TOKEN)));
    // A second window uses the same way.
    let again = two.open().await;
    assert_eq!((again.0, two.fake.started()), (address, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_page_of_this_eva_on_this_computer_can_open_another_one() {
    let _ports = DOOR_PORTS.read().await;
    let two = two().await;
    let own_port = two.base.rsplit(':').next().unwrap();
    let plain = || agent().post(&format!("{}/api/local/open-eva", two.base));
    let name = || Some(json!({"name": "gpu-box"}));
    let elsewhere = [
        // A command, a script or an agent.
        plain(),
        // A page of another site, and the page of an Eva that was opened through a door.
        plain().set("Origin", "http://127.0.0.1:24300").set("Sec-Fetch-Site", "same-site"),
        plain().set("Origin", "https://example.com").set("Sec-Fetch-Site", "cross-site"),
        // Somebody at another computer, who reaches this Eva through a forward to another port.
        plain().set("Host", "127.0.0.1:24305").set("Origin", "http://127.0.0.1:24305").set("Sec-Fetch-Site", "same-origin"),
        // A phone, and a proxy on this computer.
        plain().set("Host", &format!("192.0.2.7:{own_port}")).set("Origin", &format!("http://192.0.2.7:{own_port}")).set("Sec-Fetch-Site", "same-origin"),
        two.page("/api/local/open-eva").set("X-Forwarded-For", "192.0.2.7"),
    ];
    for request in elsewhere {
        let said = send(request.clone(), name()).await.unwrap();
        assert_eq!((said.0, &said.1["code"]), (403, &json!("local_desktop")), "{request:?}");
    }
    assert_eq!(two.fake.started(), 0);
    let list = |host: &str| agent().get(&format!("{}/api/local/open-eva", two.base)).set("Host", host);
    let own = send(list(&format!("127.0.0.1:{own_port}")), None).await.unwrap().1;
    assert_eq!(own, json!({"here": true, "computers": [{"name": "gpu-box", "address": BOX, "door": "idle", "answered": null}]}));
    assert_eq!(send(list("127.0.0.1:24305"), None).await.unwrap().1["here"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_reason_why_it_cannot_be_opened_has_its_own_sentence() {
    let _ports = DOOR_PORTS.read().await;
    let two = two().await;
    let says = async |code: &str, words: &str| {
        let (status, said) = two.press("/api/local/open-eva").await;
        // A page takes 500 and above for trouble with this Eva, and she is well.
        assert_eq!((status, &said["code"]), (409, &json!(code)), "{said}");
        assert!(said["error"].as_str().unwrap().contains(words), "{said}");
    };
    let answers = |answer: Value| *two.fake.answer.lock().unwrap() = Some(answer);
    // What an Eva from before this answers.
    answers(json!({"no": "unreadable"}));
    says("too_old", "Update it there").await;
    answers(json!({"no": "own_address", "address": "https://eva.example.com"}));
    says("own_address", "https://eva.example.com").await;
    answers(json!({"no": "own_address", "address": "javascript:alert(1)"}));
    says("own_address", "its own web address.").await;
    for odd in [json!({"ok": true}), json!({"ok": true, "code": "abc&at=x", "port": 1}), json!({"ok": true, "code": "0".repeat(32), "port": 70000})] {
        answers(odd);
        says("failed", "Try again").await;
    }
    *two.fake.answer.lock().unwrap() = None;
    two.fake.away.store(true, Ordering::SeqCst);
    says("not_opened", "no answer").await;
    two.fake.away.store(false, Ordering::SeqCst);

    // What this Eva says about herself.
    let mut there = two.fake.there.lock().unwrap().clone();
    let no = |st: &AppState| there::read(&there::answer(st)).unwrap_err();
    let bearer = there.api_bearer.take();
    assert_eq!(no(&there).code(), "no_token");
    there.api_bearer = bearer;
    Arc::make_mut(&mut there.cfg).server.bind = "192.0.2.10:4310".into();
    assert_eq!(no(&there).code(), "own_address");
    Arc::make_mut(&mut there.cfg).server.bind = "0.0.0.0:4310".into();
    assert_eq!(there::read(&there::answer(&there)).unwrap().1, 4310);
    Arc::make_mut(&mut there.cfg).server.cf_access_allowed_emails = vec!["owner@example.com".into()];
    assert_eq!(no(&there).code(), "own_address");

    let nobody = send(two.page("/api/local/open-eva"), Some(json!({"name": "other-box"}))).await.unwrap();
    assert_eq!((nobody.0, &nobody.1["code"]), (404, &json!("no_computer")));
    // One that is stopped is started from here.
    *two.fake.problem.lock().unwrap() = Some(Problem::NotRunning);
    says("not_running", "eva service start").await;
    assert_eq!(two.press("/api/local/open-eva/start").await.0, 200);
    assert!(audit(&two.here).contains("other_eva_started computer=gpu-box result=done"));
    two.open().await;
    assert_eq!(two.press("/api/local/open-eva/start").await.1["code"], "not_started");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_finds_its_way_again_after_a_break_a_sleep_and_a_restart_there() {
    let _ports = DOOR_PORTS.read().await;
    let two = two().await;
    let (address, _) = two.open().await;
    assert_eq!(send(health(&address), None).await.unwrap().0, 200);

    two.fake.break_ssh();
    assert_eq!(send(health(&address), None).await.unwrap().0, 200, "the next request starts ssh again");
    assert_eq!(two.fake.started(), 2);

    // After a sleep the connection is dead and ssh does not know it.
    two.fake.hangs.store(true, Ordering::SeqCst);
    two.becomes("away").await;
    two.fake.hangs.store(false, Ordering::SeqCst);
    assert_eq!(send(health(&address), None).await.unwrap().0, 200);
    two.becomes("open").await;

    // The Eva there stops. A request fails, and somebody who loads the page reads why.
    two.other.abort();
    two.becomes("stopped").await;
    assert!(send(health(&address), None).await.is_err());
    two.fake.break_ssh();
    two.fake.away.store(true, Ordering::SeqCst);
    let door = address.strip_prefix("http://").unwrap().to_string();
    let load = move || {
        let mut page = TcpStream::connect(door).unwrap();
        page.write_all(b"GET /app/ HTTP/1.1\r\nHost: x\r\nSec-Fetch-Mode: navigate\r\n\r\n").unwrap();
        let mut said = String::new();
        page.read_to_string(&mut said).unwrap();
        said
    };
    let said = tokio::task::spawn_blocking(load).await.unwrap();
    assert!(said.starts_with("HTTP/1.1 503") && said.ends_with("does not answer. Eva keeps trying."), "{said}");
    assert!(send(health(&address), None).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn ssh_ends_when_nobody_uses_it_and_the_door_keeps_its_port() {
    let _ports = DOOR_PORTS.write().await;
    let two = two().await;
    let (address, _) = two.open().await;
    assert_eq!(two.state().await, "open");
    two.becomes("idle").await;
    assert!(two.fake.ssh.lock().unwrap().is_none());
    assert_eq!(send(health(&address), None).await.unwrap().0, 200);

    // Eva here starts again. The page that is still open finds its way.
    let way = Arc::clone(&two.fake) as Arc<dyn Way>;
    let home = two.fake.home.clone();
    let port: u16 = address.rsplit(':').next().unwrap().parse().unwrap();
    let kept = machines(&home).eva_doors()[0].1;
    assert_eq!((kept.port, kept.there), (port, two.fake.port));
    two.here.db.doors.end_all().await;
    assert!(two.fake.ssh.lock().unwrap().is_none(), "no way stays behind while she is stopped");
    assert!(send(health(&address), None).await.is_err());
    two.here.db.doors.restore(Arc::clone(&way)).await;
    assert_eq!(send(health(&address), None).await.unwrap().0, 200);

    // A day after the last use a page alone starts nothing.
    two.here.db.doors.end(BOX).await;
    machines(&home).set_eva_door(BOX, Door { until: 1, ..kept }).unwrap();
    two.here.db.doors.restore(way).await;
    let started = two.fake.started();
    assert!(send(health(&address), None).await.is_err());
    assert_eq!(two.fake.started(), started);
    assert_eq!(two.open().await.0, address, "a person opens it again, at the same address");
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_computer_ends_what_is_open_there() {
    let _ports = DOOR_PORTS.write().await;
    let two = two().await;
    let (mut address, _) = two.open().await;
    let door = address.strip_prefix("http://").unwrap().to_string();
    let mut open = TcpStream::connect(&door).unwrap();
    assert_eq!(send(health(&address), None).await.unwrap().0, 200);
    // With the command, which this Eva hears nothing of.
    machines(&two.fake.home).remove(BOX).unwrap();
    let cut = tokio::task::spawn_blocking(move || {
        open.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        open.read(&mut [0; 8])
    });
    assert!(matches!(cut.await.unwrap(), Ok(0)) , "the open connection ends");
    // The command gives us no acknowledgement. The page and the listener each learn of
    // removal independently, so the page can close first.
    tokio::time::timeout(Duration::from_secs(5), async {
        while !closed(&address).await {
            tokio::task::yield_now().await;
        }
    }).await.expect("the listener ends after removal by command");
    assert!(machines(&two.fake.home).eva_doors().is_empty());
    assert_eq!(two.press("/api/local/open-eva").await.0, 404);

    // Added again, it is opened like a new one.
    machines(&two.fake.home).save("gpu-box", BOX).unwrap();
    let before = std::mem::replace(&mut address, two.open().await.0);
    assert_ne!(address, before, "a page that is still open there never meets another Eva");
    assert_eq!(send(health(&address), None).await.unwrap().0, 200);
    two.here.db.doors.end(BOX).await;
    assert_eq!(two.here.db.doors.state(BOX), DoorState::Idle);
    assert!(two.fake.ssh.lock().unwrap().is_none(), "end returned with ssh still running");
    assert!(closed(&address).await, "end returned with the door still listening");
}

#[test]
fn the_page_knows_the_ports_that_lead_elsewhere() {
    let script = std::str::from_utf8(eva_web::asset("ui/visit-boot.js").unwrap().bytes).unwrap();
    assert!(script.contains(&format!("FIRST = {}, LAST = {}", PORTS.start(), PORTS.end())), "a page on such a port keeps no sign-in");
}

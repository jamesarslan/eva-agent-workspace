//! Walks through made-up pages with a real browser and no model. Skipped
//! when this computer has no browser.
use super::*;
use std::net::TcpListener;
use std::sync::Mutex;

const PAGES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/computer-use");

type Hits = Arc<Mutex<Vec<String>>>;

fn extra(name: &str) -> Option<&'static str> {
    Some(match name {
        "ask" => "<title>Ask</title><button onclick=\"fetch('/hit/'+confirm('Delete the plan?'))\">Delete plan</button><button onclick=\"alert('Saved for you');this.textContent='Done'\">Tell me</button>",
        "popup" => "<title>Popup</title><a href='/second' target='_blank'>Second page</a>",
        "app" => "<title>Before</title><button onclick=\"history.pushState(0,'','/app?step=2');setTimeout(()=>{document.title='After';this.textContent='Changed'},300)\">Go on</button>",
        "lost" => "<title>Lost</title><a href='http://127.0.0.1:1/'>Nowhere</a>",
        "second" => "<title>Second</title><h1>Second page</h1>",
        "cover" => "<title>Cover</title><button style='position:absolute;left:50px;top:50px'>Under</button><div style='position:absolute;inset:0;background:#eee'>Please wait</div>",
        "shift" => "<title>Shift</title><div id=box><button id=a onclick=\"fetch('/hit/a')\">Open first</button></div><script>setTimeout(()=>{},0);window.swap=()=>{a.textContent='Pay now'}</script><button onclick='swap()'>Swap</button>",
        "parts" => "<title>Parts</title><div id=host></div><iframe src='/second' width=300 height=100></iframe><label>Password <input type=password value=hunter22></label><label>Card number <input id=card value=4111></label><label>City <input value=Lund></label><div style='cursor:pointer' onclick=\"fetch('/hit/div')\">Plain box</div><script>host.attachShadow({mode:'open'}).innerHTML='<button>In a shadow</button>'</script>",
        "later" => "<title>Later</title><button onclick=\"fetch('/hit/go')\">Go on</button><label>City <input></label><button onclick=\"setTimeout(()=>confirm('Stay here?'),50)\">Leave</button>",
        "nested" => "<title>Nested</title><div role=button aria-label='Open the mail' onclick=\"fetch('/hit/open')\" style='width:300px;height:90px;padding:20px;background:#eee'><button style='width:250px;height:50px' onclick=\"event.stopPropagation();fetch('/hit/delete')\">Delete</button></div><a href='/second'><button>More</button></a>",
        "frame" => "<title>Frame</title><div id=box></div><script>box.innerHTML='<iframe width=300 height=100 src=\"http://localhost:'+location.port+'/pad\"></iframe>'</script>",
        "pad" => "<title>Pad</title><input autofocus onkeydown=\"fetch('/hit/key-'+event.key)\" style='width:280px;height:80px'>",
        "closed" => "<title>Closed</title><my-field></my-field><form><button role=tab>Finish</button></form><script>const box=document.querySelector('my-field').attachShadow({mode:'closed'});box.innerHTML='<input style=\"width:300px;height:60px\">'</script>",
        "date" => "<title>Date</title><form action='/result/date'><label>Day <input type=date name=day></label><button>Show</button></form>",
        "link" => "<title>Link</title><a id=a href='/second'>Read more</a><button onclick=\"a.href='/hit/other'\">Swap</button>",
        "long" => "<title>Long</title><p>Start</p><div id=old></div><script>old.innerHTML='<p>Old</p>'.repeat(90).replace(/Old/g,(w,i)=>w+i)</script><button onclick=\"box.innerHTML=Array.from({length:30},(_,i)=>'<p>Line '+i+' '+'word '.repeat(30)+'</p>').join('')\">Show all</button><div id=box></div>",
        "far" => "<title>Far</title><p>Top</p><div style='height:3000px'></div><button onclick=\"fetch('/hit/far')\">Far away</button>",
        "wall" => "<title>One moment</title><p>Verify that you are human to go on.</p><div class='cf-turnstile' style='width:300px;height:65px;background:#eee'></div>",
        "sorry" => "<title>Hold on</title><p>Our systems have detected unusual traffic from your computer network.</p><button>Submit</button>",
        "contact" => "<title>Contact</title><label>Name <input></label><div id=box></div><button>Send</button><script>box.innerHTML='<iframe width=300 height=80 src=\"http://localhost:'+location.port+'/pad?/recaptcha/\"></iframe>'</script>",
        "about-checks" => "<title>About checks</title><div id=a></div><script>a.innerHTML='<p>Many sites ask: are you a robot? Here is why they do it.</p>'.repeat(40)</script>",
        "sign" => "<title>Sign</title><label>Email <input type=email autocomplete=username></label><label>Password <input type=password></label>",
        "shop" => "<title>Shop</title><p>Welcome</p><a href='/sign'>Log in</a>",
        _ => return None,
    })
}

fn pages() -> (String, Hits) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let hits = Hits::default();
    let log = hits.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let log = log.clone();
            std::thread::spawn(move || {
                let mut line = String::new();
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let _ = reader.read_line(&mut line);
                let mut header = String::new();
                while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
                    header.clear();
                }
                let path = line.split(' ').nth(1).unwrap_or("/").trim_start_matches('/');
                let name = path.split('?').next().unwrap_or("");
                if path.starts_with("result/") || path.starts_with("hit/") {
                    log.lock().unwrap().push(path.to_owned());
                }
                if name == "never" {
                    std::thread::sleep(Duration::from_secs(20));
                }
                let body = extra(name).map(String::from).unwrap_or_else(|| {
                    std::fs::read_to_string(format!("{PAGES}/{name}.html")).unwrap_or("ok".into())
                });
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            });
        }
    });
    (base, hits)
}

struct Live {
    base: String,
    hits: Hits,
    jobs: mpsc::Sender<Job>,
    out: mpsc::Receiver<Value>,
    pushed: Vec<Value>,
}
impl Live {
    fn start() -> Option<Self> {
        Self::with(Vec::new())
    }
    fn with(open: Vec<String>) -> Option<Self> {
        if browser::hidden().is_none() {
            eprintln!("skipped: no browser on this computer");
            return None;
        }
        let (base, hits) = pages();
        let (jobs, work) = mpsc::channel();
        let (send, out) = mpsc::channel();
        let inner = jobs.clone();
        std::thread::spawn(move || {
            serve_jobs(&work, inner, Arc::new(move |line| send.send(line).is_ok()))
        });
        let mut live = Self { base, hits, jobs, out, pushed: Vec::new() };
        let started = live.send(json!({"id":uuid::Uuid::new_v4().simple().to_string(),"desktop":false,"pages":open}));
        assert_eq!(started["ok"], true, "{started}");
        assert_eq!(started["live"], true);
        Some(live)
    }
    fn send(&mut self, request: Value) -> Value {
        let mut line = request.to_string().into_bytes();
        line.push(b'\n');
        self.jobs.send(Job::Line(line)).unwrap();
        loop {
            let line = self.out.recv_timeout(Duration::from_secs(25)).unwrap();
            if line.get("push").is_none() {
                return line;
            }
            self.pushed.push(line);
        }
    }
    fn act(&mut self, op: &str, element: u64) -> Value {
        self.send(json!({"op":op,"surface":"browser","element":element}))
    }
    fn settle(&mut self) -> Value {
        let mut last = Value::Null;
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(100));
            let now = self.send(json!({"op":"pulse"}));
            if now["loading"] == false && now == last {
                return now;
            }
            last = now;
        }
        panic!("the page did not settle: {last}");
    }
    /// Ask again until the page has come so far, however busy the computer is.
    fn until(&mut self, request: Value, done: fn(&Value) -> bool) {
        let mut last = Value::Null;
        for _ in 0..60 {
            last = self.send(request.clone());
            if done(&last) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the page did not come so far: {last}");
    }
    fn open(&mut self, page: &str) -> String {
        let url = format!("{}/{page}", self.base);
        assert_eq!(self.send(json!({"op":"open","url":url}))["ok"], true);
        self.settle();
        self.look()
    }
    fn look(&mut self) -> String {
        let view = self.send(json!({"op":"observe"}));
        view["text"].as_str().unwrap_or_else(|| panic!("{view}")).to_owned()
    }
    /// What the browser fetched after a step, however long a busy computer takes to begin with it.
    fn fetched(&self) -> Vec<String> {
        for _ in 0..60 {
            if !self.hits.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        self.hits()
    }
    fn hits(&self) -> Vec<String> {
        std::thread::sleep(Duration::from_millis(150));
        std::mem::take(&mut self.hits.lock().unwrap())
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.jobs.send(Job::End);
        while self.out.recv_timeout(Duration::from_secs(5)).is_ok() {}
    }
}

/// The number in front of an item, taken from the lines a model reads.
fn number(view: &str, item: &str) -> u64 {
    let at = view.find(item).unwrap_or_else(|| panic!("no {item} in:\n{view}"));
    let start = view[..at].rfind('[').unwrap();
    view[start + 1..at].trim_end_matches("] ").parse().unwrap()
}

#[test]
fn a_picture_asked_for_while_a_page_comes_in_arrives_and_holds_nothing_up() {
    let Some(mut live) = Live::start() else { return };
    for page in ["shop", "second", "form", "shop"] {
        let url = format!("{}/{page}", live.base);
        assert_eq!(live.send(json!({"op":"open","url":url}))["ok"], true);
        let opened = Instant::now();
        while opened.elapsed() < Duration::from_millis(900) {
            let asked = Instant::now();
            let picture = live.send(json!({"op":"frame"}));
            assert!(picture["image"].is_string(), "{page}: {picture}");
            assert!(asked.elapsed() < Duration::from_secs(8), "{page}: {:?}", asked.elapsed());
        }
    }
}

#[test]
fn a_browser_that_starts_again_brings_its_pages_back() {
    let Some(mut live) = Live::start() else { return };
    live.open("second");
    live.act("new", 0);
    live.open("shop?user=7");
    let left = live.send(json!({"op":"addresses"}))["addresses"].clone();
    assert_eq!(left, json!([format!("{}/shop?user=7", live.base), format!("{}/second", live.base)]));
    let mut pages: Vec<String> = serde_json::from_value(left).unwrap();
    pages.push("file:///etc/hosts".into());
    let mut again = Live::with(pages).unwrap();
    again.settle();
    assert!(again.look().contains("Welcome"));
    // The page behind loads on its own.
    again.until(json!({"op":"tabs"}), |now| now["tabs"][1]["title"] == "Second");
    let tabs = again.send(json!({"op":"tabs"}))["tabs"].clone();
    let titles: Vec<_> = tabs.as_array().unwrap().iter().map(|tab| (tab["title"].as_str().unwrap(), tab["active"] == true)).collect();
    assert_eq!(titles, [("Shop", true), ("Second", false)]);
}

#[test]
fn items_are_used_by_number_and_a_changed_page_asks_to_look_again() {
    let Some(mut live) = Live::start() else { return };

    let form = live.open("form");
    assert!(form.contains("# Ask the harbour office"), "{form}");
    for (item, text) in [("textbox \"Full name\"", "Robin"), ("textbox \"Email address\"", "robin@example.com"), ("textbox \"Your message\"", "Hello")] {
        let typed = live.send(json!({"op":"type","surface":"browser","element":number(&form, item),"text":text}));
        assert_eq!(typed, json!({"ok":true}));
    }
    let topic = number(&form, "select \"Topic\"");
    let wrong = live.send(json!({"op":"pick","element":topic,"text":"Weather"}));
    assert_eq!(wrong["problem"], "no option");
    assert!(wrong["by"].as_str().unwrap().contains("Berth booking"));
    assert_eq!(live.send(json!({"op":"pick","element":topic,"text":"berth booking"})), json!({"ok":true}));
    live.act("click", number(&form, "radio \"By post\""));
    live.act("click", number(&form, "checkbox \"I have read"));
    let changed = live.send(json!({"op":"changed"}));
    assert_eq!(changed["whole"], false);
    let lines = changed["text"].as_str().unwrap();
    assert!(lines.contains("textbox \"Full name\" value \"Robin\"") && lines.contains("chosen \"Berth booking\""), "{lines}");
    assert!(lines.contains("\"By post\" checked") && !lines.contains("Send request"), "{lines}");
    live.act("click", number(&form, "button \"Send request\""));
    live.settle();
    assert_eq!(live.fetched(), ["result/form?name=Robin&email=robin%40example.com&topic=berth&message=Hello&reply=post&rules=on"]);
    // The number belonged to the page that is gone. It is never used again.
    let old = live.act("click", number(&form, "button \"Send request\""));
    assert_eq!(old["problem"], "gone");

    // A row of a table tells equal buttons apart, and a far item is scrolled to.
    let table = live.open("table");
    let row = table.lines().find(|line| line.contains("A-103")).unwrap();
    assert!(row.contains("Harbour Foods | 1,240 EUR | Open | ["), "{row}");
    let mut all = table.clone();
    for _ in 0..4 {
        let more = live.send(json!({"op":"more"}));
        all += more["text"].as_str().unwrap();
        if more["below"] == 0 {
            break;
        }
    }
    let row = all.lines().find(|line| line.contains("A-121")).unwrap();
    let button = number(row, "button \"Mark as checked\"");
    let aim = live.act("aim", button);
    assert!(aim["near"].as_str().unwrap().starts_with("A-121 | Harbour Foods"), "{aim}");
    assert!(aim["y"].as_u64().unwrap() < u64::from(HEIGHT));
    assert_eq!(live.act("click", button), json!({"ok":true}));
    assert_eq!(live.fetched(), ["result/table?order=A-121"]);

    // The name of an item changed after the look, so it is not clicked.
    let shift = live.open("shift");
    live.act("click", number(&shift, "button \"Swap\""));
    assert_eq!(live.act("click", number(&shift, "button \"Open first\""))["problem"], "different");
    let cover = live.open("cover");
    assert!(cover.contains("\"Under\" covered"), "{cover}");
    let under = live.act("click", number(&cover, "button \"Under\""));
    assert_eq!((under["problem"].as_str(), under["by"].as_str()), (Some("covered"), Some("Please wait")));
    let far = live.open("far");
    assert_eq!(live.act("click", number(&far, "button \"Far away\"")), json!({"ok":true}));
    assert_eq!(live.fetched(), ["hit/far"]);
}

#[test]
fn private_values_shadow_parts_frames_and_dialogs_are_described() {
    let Some(mut live) = Live::start() else { return };
    let parts = live.open("parts");
    assert!(parts.contains("button \"In a shadow\"") && parts.contains("# Second page"), "{parts}");
    assert!(parts.contains("password field \"Password\" filled") && parts.contains("textbox \"Card number\" filled"), "{parts}");
    assert!(parts.contains("textbox \"City\" value \"Lund\""), "{parts}");
    assert!(!parts.contains("hunter22") && !parts.contains("4111"));
    let aim = live.act("aim", number(&parts, "password field"));
    assert_eq!(aim["secret"], true);
    live.act("click", number(&parts, "clickable \"Plain box\""));
    assert_eq!(live.fetched(), ["hit/div"]);

    // The page behind a dialog cannot be used, so only the dialog is listed.
    let front = live.open("dialog");
    assert!(front.contains("News from the workshop") && !front.contains("Winter plan"), "{front}");
    live.act("click", number(&front, "button \"No thanks\""));
    let drafts = live.send(json!({"op":"changed"}));
    assert_eq!(drafts["whole"], true);
    assert!(drafts["text"].as_str().unwrap().contains("Winter plan"));
}

#[test]
fn questions_new_tabs_errors_and_slow_sites_never_end_the_screen() {
    let Some(mut live) = Live::start() else { return };
    let ask = live.open("ask");
    assert_eq!(live.act("click", number(&ask, "button \"Delete plan\"")), json!({"ok":true}));
    let state = live.send(json!({"op":"pulse"}));
    assert_eq!(state["dialog"]["text"], "Delete the plan?");
    assert_eq!(live.send(json!({"op":"observe"}))["error"], "dialog");
    assert_eq!(live.send(json!({"op":"dismiss"}))["ok"], true);
    live.settle();
    assert_eq!(live.fetched(), ["hit/false"]);
    live.act("click", number(&ask, "button \"Tell me\""));
    let state = live.settle();
    assert_eq!(state["said"], "Saved for you");
    assert!(live.look().contains("button \"Done\""));

    let popup = live.open("popup");
    live.act("click", number(&popup, "link \"Second page\""));
    let state = live.settle();
    assert_eq!(state["page"]["title"], "Second");
    assert_eq!(live.send(json!({"op":"tabs"}))["tabs"].as_array().unwrap().len(), 2);

    // Nothing listens on this port any more.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    live.send(json!({"op":"open","url":format!("http://127.0.0.1:{closed}/")}));
    live.settle();
    let state = live.send(json!({"op":"tabs"}));
    assert_eq!(state["problem"], json!({"code":"refused","host":"127.0.0.1"}), "{state}");
    // The same for a link of a page, which nobody asked Chrome for by address.
    let lost = live.open("lost");
    live.act("click", number(&lost, "link \"Nowhere\""));
    live.settle();
    assert_eq!(live.send(json!({"op":"tabs"}))["problem"], json!({"code":"other","host":"127.0.0.1"}));

    let begun = Instant::now();
    let url = format!("{}/never", live.base);
    live.send(json!({"op":"open","url":url}));
    assert_eq!(live.send(json!({"op":"pulse"}))["opening"], true);
    assert!(live.send(json!({"op":"tabs"}))["problem"].is_null());
    assert!(live.open("second").contains("# Second page"));
    assert!(begun.elapsed() < Duration::from_secs(10));
}

#[test]
fn live_pictures_follow_the_page_only_while_somebody_looks() {
    let Some(mut live) = Live::start() else { return };
    live.open("tabs");
    assert!(live.pushed.is_empty());
    let size = |line: &Value| {
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD.decode(line["image"].as_str().unwrap()).unwrap();
        let at = bytes.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
        u16::from_be_bytes([bytes[at + 7], bytes[at + 8]])
    };
    let watch = |live: &mut Live, sharp: bool| {
        live.pushed.clear();
        live.send(json!({"op":"cast","on":true,"sharp":sharp}));
        let until = Instant::now() + Duration::from_millis(900);
        while let Ok(line) = live.out.recv_timeout(until.saturating_duration_since(Instant::now())) {
            live.pushed.push(line);
        }
        let frames: Vec<_> = live.pushed.iter().filter(|l| l["push"] == "frame").map(size).collect();
        // A page at rest sends its picture once or twice, not all the time.
        assert!((1..=3).contains(&frames.len()), "{frames:?}");
        frames[0]
    };
    assert_eq!(watch(&mut live, false), WIDTH);
    // An old test browser may not draw at twice the size.
    assert!([WIDTH, 2 * WIDTH].contains(&watch(&mut live, true)));
    let page = live.pushed.iter().find(|l| l["push"] == "page").unwrap();
    assert!(page["url"].as_str().unwrap().ends_with("/tabs"));

    // A page that never loads anew still changes its address and its title.
    let app = live.open("app");
    live.act("click", number(&app, "button \"Go on\""));
    let until = Instant::now() + Duration::from_secs(6);
    loop {
        let line = live.out.recv_timeout(until.saturating_duration_since(Instant::now())).expect("the new title");
        if line["tabs"][0]["title"] == "After" {
            assert!(line["url"].as_str().unwrap().ends_with("/app?step=2"), "{line}");
            break;
        }
    }
    live.send(json!({"op":"cast"}));
    live.pushed.clear();
    live.open("list");
    assert!(live.pushed.is_empty());
}

#[test]
fn a_page_that_says_it_is_searching_is_not_read_too_early() {
    let Some(mut live) = Live::start() else { return };
    let view = live.open("search");
    let field = number(&view, "textbox");
    live.send(json!({"op":"type","surface":"browser","element":field,"text":"paper lantern","enter":true}));
    assert_eq!(live.send(json!({"op":"pulse"}))["waiting"], "Searching…");
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(live.send(json!({"op":"pulse"}))["waiting"], "");
    let found = live.send(json!({"op":"changed"}));
    let text = found["text"].as_str().unwrap();
    assert!(text.contains("link \"Paper lantern, large\"") && !text.contains("Craft library"), "{text}");
}

#[test]
fn a_step_that_was_not_carried_out_is_never_reported_as_done() {
    let Some(mut live) = Live::start() else { return };
    // The page asks something while the person still reads the card.
    let later = live.open("later");
    live.act("click", number(&later, "button \"Leave\""));
    live.until(json!({"op":"pulse"}), |now| now["dialog"]["text"] == "Stay here?");
    let steps = [
        json!({"op":"click","surface":"browser","element":number(&later, "button \"Go on\"")}),
        json!({"op":"type","surface":"browser","element":number(&later, "textbox \"City\""),"text":"Lund"}),
        json!({"op":"key","surface":"browser","key":"Enter"}),
    ];
    for step in steps {
        assert_eq!(live.send(step.clone())["error"], "dialog", "{step}");
    }
    live.send(json!({"op":"dismiss"}));
    live.settle();
    assert!(live.hits().is_empty());
    assert!(live.look().contains("textbox \"City\" empty"));

    // Nothing lies before the first page or after the last one.
    assert_eq!(live.send(json!({"op":"forward"}))["problem"], "no page");

    // Enter also follows a date, which is not typed letter by letter.
    let date = live.open("date");
    let day = number(&date, "date field");
    live.send(json!({"op":"type","surface":"browser","element":day,"text":"2026-05-01","enter":true}));
    live.settle();
    assert_eq!(live.fetched(), ["result/date?day=2026-05-01"]);
}

#[test]
fn a_click_never_reaches_another_item_or_address_than_the_one_named() {
    let Some(mut live) = Live::start() else { return };
    let nested = live.open("nested");
    let mail = number(&nested, "button \"Open the mail\"");
    assert_eq!(live.act("click", mail), json!({"ok":true}));
    assert_eq!(live.fetched(), ["hit/open"]);
    // A point on the inner button does not count as the outer one.
    let aim = live.act("aim", number(&nested, "button \"Delete\""));
    let step = json!({"op":"click","surface":"browser","element":mail,"x":aim["x"],"y":aim["y"]});
    assert_eq!(live.send(step)["problem"], "moved");
    assert!(live.hits().is_empty());
    // A link around a button with the same words is one and the same.
    live.act("click", number(&nested, "link \"More\""));
    assert_eq!(live.settle()["page"]["title"], "Second");

    let link = live.open("link");
    let more = number(&link, "link \"Read more\"");
    assert!(live.act("aim", more)["href"].as_str().unwrap().ends_with("/second"));
    live.act("click", number(&link, "button \"Swap\""));
    assert_eq!(live.act("click", more)["problem"], "different");
    assert!(live.hits().is_empty());
}

#[test]
fn a_field_that_cannot_be_seen_is_named_as_such() {
    let Some(mut live) = Live::start() else { return };
    let frame = live.open("frame");
    assert!(frame.contains("not readable"), "{frame}");
    live.send(json!({"op":"click","surface":"browser","x":150,"y":60}));
    live.until(json!({"op":"aim","surface":"browser"}), |aim| aim["unseen"] == true);

    live.open("closed");
    live.send(json!({"op":"click","surface":"browser","x":100,"y":30}));
    live.until(json!({"op":"aim","surface":"browser"}), |aim| aim["unseen"] == true);
    // A button that sends its form does so in any role.
    let tab = live.look();
    assert_eq!(live.act("aim", number(&tab, "tab \"Finish\""))["submits"], true);
    assert_eq!(live.act("aim", number(&tab, "tab \"Finish\""))["unseen"], false);
}

#[test]
fn no_name_for_this_computer_leads_to_evas_own_port() {
    let Some(mut live) = Live::start() else { return };
    let (own, hits) = pages();
    let port = own.rsplit(':').next().unwrap();
    serving(port.parse().unwrap());
    drop(live);
    live = Live::start().unwrap();
    for name in ["127.0.0.1", "localhost", "localhost.", "app.localhost", "[::1]", "[::ffff:127.0.0.1]", "0.0.0.0", "eva.example.com"] {
        live.send(json!({"op":"open","url":format!("http://{name}:{port}/hit/reached")}));
        live.settle();
        let shown = live.send(json!({"op":"tabs"}));
        assert_eq!(shown["problem"]["code"], "own", "{name}: {shown}");
    }
    assert!(hits.lock().unwrap().is_empty());
    assert!(live.open("second").contains("# Second page"));
    // A website on a usual web port stays open.
    assert!(!browser::keep_out(443).contains("MAP *:443 "));
    assert!(browser::keep_out(443).contains("MAP *:24300 ") && browser::keep_out(4310).contains("MAP *:24339 "));
}

#[test]
fn a_long_change_says_that_there_is_more() {
    let Some(mut live) = Live::start() else { return };
    let long = live.open("long");
    live.act("click", number(&long, "button \"Show all\""));
    live.settle();
    let changed = live.send(json!({"op":"changed","size":900}));
    assert_eq!(changed["whole"], true, "{changed}");
    assert!(changed["below"].as_u64().unwrap() > 20);
}

#[test]
fn a_check_for_robots_is_named_only_where_it_stands_in_the_way() {
    let Some(mut live) = Live::start() else { return };
    let read = json!({"op":"read"});
    for (page, robot) in [("wall", "Cloudflare"), ("sorry", "a check of the site"), ("about-checks", ""), ("second", ""), ("contact", "")] {
        live.open(page);
        assert_eq!(live.send(json!({"op":"pulse"}))["robot"], robot, "{page}");
        assert_eq!(live.send(read.clone())["robot"], robot, "{page}");
    }
    // A form beside a check can be filled in. The check itself is for the person.
    let contact = live.open("contact");
    assert!(contact.contains("textbox \"Name\"") && contact.contains("(a check for robots by reCAPTCHA, only the person may answer it)"), "{contact}");
    assert_eq!(live.act("aim", number(&contact, "button \"Send\""))["robot"], "");
    let check = live.send(json!({"op":"aim","surface":"browser","x":150,"y":70}));
    assert_eq!(check["check"], "reCAPTCHA", "{check}");
    let state = live.send(json!({"op":"pulse"}));
    assert_eq!((&state["robot"], &state["check"]), (&json!(""), &json!("reCAPTCHA")));
    for (page, login) in [("sign", "form"), ("shop", "link"), ("second", "")] {
        live.open(page);
        assert_eq!(live.send(read.clone())["login"], login, "{page}");
    }
}

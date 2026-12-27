//! Signing in to a server in the browser, against a small server and sign-in service on this
//! computer. The test plays the browser.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use eva_plugins::connect::sign_in::{offered, SLOT};
use eva_plugins::connect::{understand, Trouble};
use eva_plugins::{Catalog, FakeProgramLookup, Harness, MemoryVault, PluginStore, RowStatus, DEFAULT_CATALOG_JSON};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::Url;

#[derive(Default)]
struct Service {
    base: String,
    /// The token that works now, and how often one was made.
    made: usize,
    challenge: String,
    redirect: String,
    /// Seconds a token lasts.
    lasts: i64,
    revoked: bool,
    issuer: Option<String>,
    methods: Option<Value>,
    resource: Option<String>,
}

type Shared = Arc<Mutex<Service>>;

fn service() -> Shared {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let shared = Arc::new(Mutex::new(Service { base, lasts: 3600, ..Service::default() }));
    let own = Arc::clone(&shared);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let own = Arc::clone(&own);
            std::thread::spawn(move || answer(stream, &own));
        }
    });
    shared
}

fn answer(mut stream: TcpStream, service: &Mutex<Service>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut line, mut length, mut token, mut path) = (String::new(), 0, String::new(), String::new());
    while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
        if path.is_empty() {
            path = line.split(' ').nth(1).unwrap_or_default().to_string();
        }
        let lower = line.to_lowercase();
        if let Some(n) = lower.strip_prefix("content-length:") {
            length = n.trim().parse().unwrap();
        }
        if let Some((_, t)) = line.split_once("Bearer ") {
            token = t.trim().to_string();
        }
        line.clear();
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let body = String::from_utf8(body).unwrap();
    let mut s = service.lock().unwrap();
    let base = s.base.clone();
    let form: BTreeMap<String, String> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
    let new_token = |s: &mut Service| {
        s.made += 1;
        (200, json!({"access_token": format!("demo-access-{}", s.made), "refresh_token": format!("demo-refresh-{}", s.made), "token_type": "Bearer", "expires_in": s.lasts}))
    };
    let (status, reply) = match path.as_str() {
        "/.well-known/oauth-protected-resource/mcp" => (200, json!({"resource": s.resource.clone().unwrap_or(format!("{base}/mcp")), "authorization_servers": [base], "scopes_supported": ["notes"]})),
        "/.well-known/oauth-authorization-server" => (200, json!({"issuer": s.issuer.clone().unwrap_or(base.clone()), "authorization_endpoint": format!("{base}/authorize"),
            "token_endpoint": format!("{base}/token"), "registration_endpoint": format!("{base}/register"), "code_challenge_methods_supported": s.methods.clone().unwrap_or(json!(["S256"]))})),
        "/register" => {
            let ask: Value = serde_json::from_str(&body).unwrap();
            s.redirect = ask["redirect_uris"][0].as_str().unwrap().to_string();
            (201, json!({"client_id": "demo-client"}))
        }
        "/token" if form["resource"] != format!("{base}/mcp") || form["client_id"] != "demo-client" => (400, json!({"error": "invalid_target"})),
        "/token" if form["grant_type"] == "authorization_code" => {
            let fits = URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes())) == s.challenge;
            if fits && form["code"] == "demo-code" && form["redirect_uri"] == s.redirect { new_token(&mut s) } else { (400, json!({"error": "invalid_grant"})) }
        }
        // Each renewal works once.
        "/token" if !s.revoked && form["refresh_token"] == format!("demo-refresh-{}", s.made) => new_token(&mut s),
        "/token" => (400, json!({"error": "invalid_grant", "error_description": "demo-refresh was used"})),
        "/mcp" if s.made > 0 && token == format!("demo-access-{}", s.made) => {
            let ask: Value = serde_json::from_str(&body).unwrap_or_default();
            let result = match ask["method"].as_str() {
                Some("initialize") => json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "demo", "version": "1"}}),
                Some("tools/list") => json!({"tools": [{"name": "find_note", "inputSchema": {"type": "object"}}]}),
                _ => json!({}),
            };
            (200, json!({"jsonrpc": "2.0", "id": ask["id"], "result": result}))
        }
        "/mcp" => (401, json!({})),
        _ => (404, json!({})),
    };
    let text = reply.to_string();
    let _ = write!(stream, "HTTP/1.1 {status} Demo\r\nWWW-Authenticate: Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource/mcp\"\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
}

/// What a browser gets from Eva's own page. It follows a redirect as a browser does.
fn browse(address: &str) -> String {
    let url = Url::parse(address).unwrap();
    let mut stream = TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
    write!(stream, "GET {}?{} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n", url.path(), url.query().unwrap_or_default()).unwrap();
    let mut text = String::new();
    stream.read_to_string(&mut text).unwrap();
    assert!(text.contains("default-src 'none'") && text.contains("Cache-Control: no-store") && text.contains("Referrer-Policy: no-referrer"), "{text}");
    match text.split_once("Location: ") {
        Some((_, to)) => browse(url.join(to.lines().next().unwrap()).unwrap().as_str()),
        None => text,
    }
}

/// The page may name the app and say what happened. Everything the browser or the app sent stays out.
fn shows_nothing_private(shown: &str, state: &str) {
    for private in ["demo-", state, "code=", "state=", "<script", "src=", "http-equiv", "<Tasks>"] {
        assert!(!shown.contains(private), "{private}: {shown}");
    }
}

/// Sign in as a person would: open the page, agree, and come back with the code.
fn sign_in(service: &Shared) -> Result<String, String> {
    let address = format!("{}/mcp", service.lock().unwrap().base);
    let waiting = offered(&address).expect("a sign-in is offered").begin("Notes & <Tasks>", Some("http://127.0.0.1:8137".into()))?;
    let page = Url::parse(&waiting.open).unwrap();
    let ask: BTreeMap<String, String> = page.query_pairs().into_owned().collect();
    assert_eq!((ask["response_type"].as_str(), ask["code_challenge_method"].as_str(), ask["scope"].as_str()), ("code", "S256", "notes"));
    assert_eq!(ask["resource"], address);
    service.lock().unwrap().challenge = ask["code_challenge"].clone();
    let back = ask["redirect_uri"].clone();
    assert!(back.starts_with("http://127.0.0.1:"), "{back}");
    let browser = std::thread::spawn(move || {
        assert!(browse(&format!("{back}?code=demo-code&state=wrong")).contains("not part of a sign-in"));
        assert!(browse(&format!("{back}/other?state={}", ask["state"])).starts_with("HTTP/1.1 404"));
        let address = format!("{back}?code=demo-code&state={}", ask["state"]);
        let shown = browse(&address);
        shows_nothing_private(&shown, &ask["state"]);
        // The link was pressed twice, and somebody loads the page again.
        let again = browse(&address);
        shows_nothing_private(&again, &ask["state"]);
        assert_eq!(browse(&back.replace("/callback", "/done")), shown);
        (shown, again)
    });
    let done = waiting.finish(Duration::from_secs(20), &AtomicBool::new(false));
    let (shown, again) = browser.join().unwrap();
    assert!(shown.contains(r#"<a href="http://127.0.0.1:8137">Go back to Eva</a>"#) && shown.contains("Notes &amp; &lt;Tasks&gt;"), "{shown}");
    assert!(shown.contains(if done.is_ok() { "You are signed in to Notes" } else { "Try again" }), "{shown}");
    assert!(again.contains(if done.is_ok() { "already done" } else { "no longer waits" }), "{again}");
    done
}

fn store(home: &tempfile::TempDir) -> PluginStore<MemoryVault> {
    PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap()
}

fn connected(store: &mut PluginStore<MemoryVault>, service: &Shared) -> String {
    let mut server = understand(&format!("{}/mcp", service.lock().unwrap().base), store.catalog()).unwrap().remove(0);
    let saved = sign_in(service).unwrap();
    server.use_sign_in();
    store.save_understood(&server, "", &BTreeMap::new(), &BTreeMap::from([(SLOT.to_string(), saved)])).unwrap().id
}

#[test]
fn a_person_signs_in_in_the_browser_and_the_tokens_stay_in_the_vault() {
    let (home, service) = (tempfile::tempdir().unwrap(), service());
    let mut store = store(&home);
    let id = connected(&mut store, &service);
    assert_eq!(store.check_connection(&id, &FakeProgramLookup::empty()).unwrap().len(), 1);
    for file in std::fs::read_dir(home.path()).unwrap().flatten().filter(|f| f.path().is_file()) {
        let text = std::fs::read_to_string(file.path()).unwrap_or_default();
        assert!(!text.contains("demo-access") && !text.contains("demo-refresh"), "{:?}", file.path());
    }
    store.delete_account(&id).unwrap();
    assert!(store.vault().items().is_empty(), "nothing of a sign-in stays");
}

/// Settings prepared for another program hold the token that works now, and nothing it could renew.
#[test]
fn another_program_gets_only_the_present_token() {
    let (home, service) = (tempfile::tempdir().unwrap(), service());
    service.lock().unwrap().lasts = 1;
    let mut store = store(&home);
    let id = connected(&mut store, &service);
    service.lock().unwrap().lasts = 3600;
    let project = tempfile::tempdir().unwrap();
    store.set_enabled(&id, Some(Harness::Claude), Some(project.path()), true, false).unwrap();

    let (rows, sent) = store.rows_resolved(project.path(), Harness::Claude, &BTreeSet::new()).unwrap();
    assert_eq!(rows[0].status, RowStatus::Sent, "{}", rows[0].reason);
    let values: Vec<&str> = sent.iter().map(|(_, value)| value.expose()).collect();
    assert_eq!(values, ["demo-access-2"]);
    let again = store.launch_env([&rows[0].server]).unwrap();
    assert_eq!(again.iter().map(|(_, value)| value.expose()).collect::<Vec<_>>(), ["demo-access-2"]);
    assert!(!format!("{rows:?}{sent:?}").contains("demo-"));

    service.lock().unwrap().lasts = 1;
    store.sign_in_again(&id, &sign_in(&service).unwrap()).unwrap();
    service.lock().unwrap().revoked = true;
    let (rows, sent) = store.rows_resolved(project.path(), Harness::Claude, &BTreeSet::new()).unwrap();
    assert_eq!((&rows[0].status, sent.is_empty()), (&RowStatus::Skipped, true));
    assert_eq!(rows[0].reason, "Your sign-in has ended. Sign in again in Plugins, or with `eva mcp add`.");
}

#[test]
fn a_sign_in_is_renewed_once_even_when_two_ask_at_the_same_time() {
    let (home, service) = (tempfile::tempdir().unwrap(), service());
    service.lock().unwrap().lasts = 1;
    let mut store = store(&home);
    let id = connected(&mut store, &service);
    service.lock().unwrap().lasts = 3600;
    std::thread::scope(|s| {
        let asks: Vec<_> = (0..4).map(|_| s.spawn(|| store.mcp_config(&id, &FakeProgramLookup::empty()).is_ok())).collect();
        assert!(asks.into_iter().all(|a| a.join().unwrap()));
    });
    assert_eq!(service.lock().unwrap().made, 2, "one sign-in and one renewal");
    assert!(store.check_connection(&id, &FakeProgramLookup::empty()).is_ok());
}

#[test]
fn an_ended_sign_in_says_so_and_a_new_one_keeps_the_choices() {
    let (home, service) = (tempfile::tempdir().unwrap(), service());
    service.lock().unwrap().lasts = 1;
    let mut store = store(&home);
    let id = connected(&mut store, &service);
    store.share_connection(&id, None).unwrap();
    store.allow_tool(&id, "find_note").unwrap();
    service.lock().unwrap().revoked = true;
    let trouble = store.check_connection(&id, &FakeProgramLookup::empty()).unwrap_err();
    assert_eq!(trouble, Trouble::Ended);
    let refused = store.mcp_config(&id, &FakeProgramLookup::empty()).unwrap_err().to_string();
    assert!(refused.contains("sign-in has ended") && !refused.contains("demo-"), "{refused}");

    let mut now = service.lock().unwrap();
    (now.revoked, now.lasts) = (false, 3600);
    drop(now);
    store.sign_in_again(&id, &sign_in(&service).unwrap()).unwrap();
    assert!(store.check_connection(&id, &FakeProgramLookup::empty()).is_ok());
    assert_eq!(store.account(&id).unwrap().allowed_tools, ["find_note"]);
}

/// The catalogue Eva ships, with every sign-in at the server of this test.
fn with_apps(home: &tempfile::TempDir, service: &Shared) -> PluginStore<MemoryVault> {
    let mut all: Value = serde_json::from_str(DEFAULT_CATALOG_JSON).unwrap();
    for app in all["services"].as_array_mut().unwrap() {
        if app.get("sign_in").is_some() {
            app["sign_in"] = json!(format!("{}/mcp", service.lock().unwrap().base));
        }
    }
    PluginStore::new(home.path(), Catalog::from_json_str(&all.to_string()).unwrap(), MemoryVault::new())
}

#[test]
fn an_app_of_the_catalogue_is_connected_with_a_sign_in_and_keeps_its_name() {
    let (home, service) = (tempfile::tempdir().unwrap(), service());
    let mut store = with_apps(&home, &service);
    // Nothing is installed here. Notion with a key would need Node.js.
    let nothing = FakeProgramLookup::empty();
    let mut notion = understand("notion", store.catalog()).unwrap().remove(0);
    assert!(notion.entry.missing_launcher(&nothing).is_some());
    let address = format!("{}/mcp", service.lock().unwrap().base);
    assert_eq!(notion.sign_in_first(), Some(address.as_str()));
    let saved = sign_in(&service).unwrap();
    notion.use_sign_in();
    assert_eq!(notion.entry.missing_launcher(&nothing), None);
    let account = store.save_understood(&notion, "", &BTreeMap::new(), &BTreeMap::from([(SLOT.to_string(), saved)])).unwrap();
    assert_eq!((account.service.as_str(), account.label.as_str(), account.signed_in, account.read_only), ("notion", "Notion", true, false));
    assert_eq!(store.check_connection(&account.id, &nothing).unwrap().len(), 1);

    let listed = store.list_plugins().unwrap();
    let row = listed.iter().find(|p| p.id == "notion").unwrap();
    assert!(row.added && !row.needs_key && row.accounts[0].ready, "{row:?}");
    assert_eq!(row.accounts[0].runs.as_deref(), Some(address.as_str()));
    assert_eq!(store.connected_to(&notion).unwrap()[0].id, account.id);

    // Another program gets the hosted server and the present token, not the downloaded program.
    let project = tempfile::tempdir().unwrap();
    store.set_enabled(&account.id, Some(Harness::Claude), Some(project.path()), true, false).unwrap();
    let (rows, sent) = store.rows_resolved(project.path(), Harness::Claude, &BTreeSet::new()).unwrap();
    assert_eq!(rows[0].status, RowStatus::Sent, "{}", rows[0].reason);
    assert_eq!(sent.iter().map(|(_, value)| value.expose()).collect::<Vec<_>>(), ["demo-access-1"]);

    // The next run of Eva reads the same account from the disk.
    let account = PluginStore::new(home.path(), store.catalog().clone(), MemoryVault::new()).account(&account.id).unwrap();
    assert!(account.signed_in && account.needs_key, "the sign-in itself is only in the key store: {account:?}");
    store.delete_account(&account.id).unwrap();
    assert!(store.vault().items().is_empty(), "nothing of a sign-in stays");
}

#[test]
fn an_app_of_the_catalogue_can_be_signed_in_again_after_the_sign_in_ended_or_got_lost() {
    let (home, service) = (tempfile::tempdir().unwrap(), service());
    service.lock().unwrap().lasts = 1;
    let mut store = with_apps(&home, &service);
    let mut linear = understand("Linear", store.catalog()).unwrap().remove(0);
    let saved = sign_in(&service).unwrap();
    linear.use_sign_in();
    let id = store.save_understood(&linear, "", &BTreeMap::new(), &BTreeMap::from([(SLOT.to_string(), saved)])).unwrap().id;
    let nothing = FakeProgramLookup::empty();
    assert!(store.check_connection(&id, &nothing).is_ok(), "it is renewed");
    service.lock().unwrap().revoked = true;
    assert_eq!(store.check_connection(&id, &nothing).unwrap_err(), Trouble::Ended);

    let mut now = service.lock().unwrap();
    (now.revoked, now.lasts) = (false, 3600);
    drop(now);
    // A key store that lost the sign-in changes nothing about how the app is connected.
    let store = PluginStore::new(home.path(), store.catalog().clone(), MemoryVault::new());
    store.sign_in_again(&id, &sign_in(&service).unwrap()).unwrap();
    assert!(store.check_connection(&id, &nothing).is_ok());
}

#[test]
fn a_key_still_works_for_an_app_with_a_sign_in() {
    let (home, service) = (tempfile::tempdir().unwrap(), service());
    let mut store = with_apps(&home, &service);
    let linear = understand("Linear", store.catalog()).unwrap().remove(0);
    let key = BTreeMap::from([("api_key".to_string(), "demo-key".to_string())]);
    let account = store.save_understood(&linear, "", &BTreeMap::new(), &key).unwrap();
    assert!(!account.signed_in && account.ready);
    assert_eq!(account.runs.as_deref(), Some(linear.entry.runs(false).as_str()));
    assert!(store.sign_in_again(&account.id, "{}").is_err(), "a key is not a sign-in");
    // A key in the text is an answer, so nothing else is offered first.
    let text = r#"{"mcpServers":{"linear":{"url":"https://mcp.linear.app/mcp","headers":{"Authorization":"Bearer demo-key"}}}}"#;
    assert_eq!(understand(text, store.catalog()).unwrap()[0].sign_in_first(), None);
}

#[test]
fn a_sign_in_that_eva_cannot_trust_is_not_offered() {
    let service = service();
    let address = format!("{}/mcp", service.lock().unwrap().base);
    assert!(offered(&address).is_some());
    service.lock().unwrap().issuer = Some("https://other.example.com".into());
    assert!(offered(&address).is_none(), "the service has another name");
    service.lock().unwrap().issuer = None;
    service.lock().unwrap().methods = Some(json!(["plain"]));
    assert!(offered(&address).is_none(), "no protection for the code");
    service.lock().unwrap().methods = None;
    service.lock().unwrap().resource = Some("https://other.example.com/mcp".into());
    assert!(offered(&address).is_none(), "the sign-in is for another server");
}

#[test]
fn waiting_ends_when_the_person_stops_it() {
    let service = service();
    let address = format!("{}/mcp", service.lock().unwrap().base);
    let stop = AtomicBool::new(false);
    stop.store(true, Ordering::Release);
    let waiting = offered(&address).unwrap().begin("Notes", None).unwrap();
    assert!(waiting.finish(Duration::from_secs(60), &stop).unwrap_err().contains("Nobody signed in"));
}

/// Open the callback of a waiting sign-in with these parameters, and hand back what both sides hear.
fn come_back(service: &Shared, with: &'static str) -> (String, String) {
    let address = format!("{}/mcp", service.lock().unwrap().base);
    let waiting = offered(&address).unwrap().begin("Notes", None).unwrap();
    let ask: BTreeMap<String, String> = Url::parse(&waiting.open).unwrap().query_pairs().into_owned().collect();
    let browser = std::thread::spawn(move || {
        // Another page that says no without knowing the sign-in ends nothing.
        assert!(browse(&format!("{}?error=access_denied&state=other", ask["redirect_uri"])).starts_with("HTTP/1.1 404"));
        let shown = browse(&format!("{}?{with}&state={}", ask["redirect_uri"], ask["state"]));
        shows_nothing_private(&shown, &ask["state"]);
        shown
    });
    let problem = waiting.finish(Duration::from_secs(20), &AtomicBool::new(false)).unwrap_err();
    (problem, browser.join().unwrap())
}

#[test]
fn a_refused_sign_in_says_why_in_plain_words_and_repeats_nothing() {
    let service = service();
    for (with, words) in [
        ("error=access_denied&error_description=demo-text", "refused, by you or by Notes"),
        ("error=temporarily_unavailable", "has a problem at the moment"),
        ("error=invalid_scope", "Use a key instead"),
        ("error=%3Cb%3Edemo-text", "Notes did not sign you in"),
        ("code=demo-old", "refused the sign-in (invalid_grant)"),
    ] {
        let (problem, shown) = come_back(&service, with);
        assert!(problem.contains(words) && shown.contains(words), "{with}: {problem} {shown}");
        assert!(shown.starts_with("HTTP/1.1 400") && !shown.contains("<a "), "{shown}");
    }
}

#[test]
fn a_page_that_is_opened_too_late_says_so() {
    let service = service();
    let address = format!("{}/mcp", service.lock().unwrap().base);
    let waiting = offered(&address).unwrap().begin("Notes", None).unwrap();
    let ask: BTreeMap<String, String> = Url::parse(&waiting.open).unwrap().query_pairs().into_owned().collect();
    assert!(waiting.finish(Duration::ZERO, &AtomicBool::new(false)).unwrap_err().contains("stopped waiting"));
    let shown = browse(&format!("{}?code=demo-code&state={}", ask["redirect_uri"], ask["state"]));
    assert!(shown.starts_with("HTTP/1.1 410") && shown.contains("no longer waits for this sign-in"), "{shown}");
    shows_nothing_private(&shown, &ask["state"]);
    assert_eq!(service.lock().unwrap().made, 0, "nobody is signed in by it");
}

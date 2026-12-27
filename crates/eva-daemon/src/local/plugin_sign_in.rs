//! Signing in to a hosted server in the browser. The person opens a link; the answer of the app
//! comes back to this computer, and Eva connects the server with it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ConnectInfo;
use axum::Extension;
use eva_plugins::connect::sign_in::{offered, SLOT};

use super::*;

/// How long Eva waits for the person.
const LONGEST: Duration = Duration::from_secs(600);

/// The sign-in that waits now. A new one takes the place of an older one.
#[derive(Clone, Default)]
struct Now(Arc<Mutex<Option<Waits>>>);

struct Waits {
    id: String,
    stop: Arc<AtomicBool>,
    result: Option<Value>,
}

impl Now {
    fn set(&self, next: Option<Waits>) {
        let before = std::mem::replace(&mut *self.0.lock().unwrap_or_else(|p| p.into_inner()), next);
        if let Some(before) = before {
            before.stop.store(true, Ordering::Release);
        }
    }

    fn with<T>(&self, id: &str, read: impl FnOnce(&mut Waits) -> T) -> Option<T> {
        let mut now = self.0.lock().unwrap_or_else(|p| p.into_inner());
        now.as_mut().filter(|w| w.id == id).map(read)
    }
}

pub(super) fn routes() -> Router<LocalState> {
    Router::new()
        .route("/api/local/plugins/sign-in", post(start))
        .route("/api/local/plugins/sign-in/{id}", get(look).delete(stop))
        .layer(Extension(Now::default()))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum What {
    /// A connected app whose sign-in ended.
    Again { account: String },
    New(Connect),
}

async fn start(
    State(state): State<LocalState>, peer: Option<Extension<ConnectInfo<std::net::SocketAddr>>>, headers: HeaderMap,
    Extension(now): Extension<Now>, Json(what): Json<What>,
) -> Response {
    // Only for a browser on this computer, because the page it gets is on this computer too.
    let direct = super::super::plugin_desktop::same_computer(peer.map(|Extension(ConnectInfo(addr))| addr), &headers);
    let back = headers.get("origin").filter(|_| direct).and_then(|origin| origin.to_str().ok()).map(str::to_string);
    answer(state, headers, move |state, db, actor| {
        let store = PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?;
        let (address, app, server) = match &what {
            What::New(body) => {
                let server = chosen(body, store.catalog())?;
                let label = body.label.trim();
                let app = if server.known || label.is_empty() { &server.entry.label } else { label };
                (server.open_address().map(str::to_string), app.to_string(), Some(server))
            }
            What::Again { account } => {
                let account = store.account(account).map_err(map_plugin_err)?;
                (account.entry(store.catalog()).and_then(|s| match &s.server {
                    Some(ServerTemplate::Http { url, .. }) if account.signed_in => Some(url.clone()),
                    _ => None,
                }), account.service_label, None)
            }
        };
        let offer = address.as_deref().and_then(offered).ok_or_else(|| bad("This server offers no sign-in that Eva can use. Use a key instead."))?;
        let site = offer.site().to_string();
        let waiting = offer.begin(&app, back).map_err(bad)?;
        let (id, end, open) = (uuid::Uuid::new_v4().simple().to_string(), Arc::new(AtomicBool::new(false)), waiting.open.clone());
        now.set(Some(Waits { id: id.clone(), stop: Arc::clone(&end), result: None }));
        let (state, db, actor, mine) = (state.clone(), db.clone(), actor.to_string(), id.clone());
        std::thread::spawn(move || {
            let done = waiting.finish(LONGEST, &end).and_then(|sign_in| {
                // Somebody pressed Cancel while the app answered.
                if end.load(Ordering::Acquire) {
                    return Err("The sign-in was stopped.".into());
                }
                let mut store = PluginStore::open_default(db.data_dir()).map_err(|e| e.to_string())?;
                finish(&state, &db, &actor, &mut store, what, server, sign_in).map_err(|e| e.to_string())
            });
            now.with(&mine, |w| w.result = Some(done.unwrap_or_else(|problem| json!({"ok": false, "problem": problem}))));
        });
        Ok(json!({"id": id, "open": open, "site": site}))
    }).await
}

fn finish<V: Vault>(state: &LocalState, db: &EvaDb, actor: &str, store: &mut PluginStore<V>, what: What, server: Option<Understood>, sign_in: String) -> Outcome {
    match (what, server) {
        (What::New(mut body), Some(mut server)) => {
            server.use_sign_in();
            body.secrets = BTreeMap::from([(SLOT.to_string(), sign_in)]);
            connect_here(state, db, actor, store, &server, &body)
        }
        (What::Again { account }, _) => {
            store.sign_in_again(&account, &sign_in).map_err(map_plugin_err)?;
            db.append_audit(actor, "plugin_sign_in", &format!("account={account}"));
            state.provider.plugins_changed();
            Ok(json!({"ok": true}))
        }
        _ => Err(bad("Try again.")),
    }
}

async fn look(State(state): State<LocalState>, headers: HeaderMap, Extension(now): Extension<Now>, AxumPath(id): AxumPath<String>) -> Response {
    answer(state, headers, move |_, _, _| {
        let result = now.with(&id, |w| w.result.clone()).ok_or_else(|| bad("Eva no longer waits for this sign-in. Start again."))?;
        Ok(json!({"waiting": result.is_none(), "result": result}))
    }).await
}

async fn stop(State(state): State<LocalState>, headers: HeaderMap, Extension(now): Extension<Now>, AxumPath(id): AxumPath<String>) -> Response {
    answer(state, headers, move |_, _, _| {
        if now.with(&id, |_| ()).is_some() {
            now.set(None);
        }
        Ok(json!({"ok": true}))
    }).await
}

#[cfg(test)]
mod tests {
    use super::super::tests::{connect_body, fixture, store};
    use super::*;
    use std::io::{Read, Write};

    /// A server that knows one token.
    fn server() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/mcp", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let (mut head, mut part) = (String::new(), [0u8; 4096]);
                while !head.ends_with(if head.starts_with("POST") { "}" } else { "\r\n\r\n" }) {
                    let Ok(n @ 1..) = stream.read(&mut part) else { break };
                    head.push_str(&String::from_utf8_lossy(&part[..n]));
                }
                let ask: Value = head.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str(b).ok()).unwrap_or_default();
                let text = json!({"jsonrpc": "2.0", "id": ask["id"], "result": {"protocolVersion": "2025-06-18", "capabilities": {},
                    "serverInfo": {"name": "demo", "version": "1"}, "tools": [{"name": "find_note", "inputSchema": {"type": "object"}}]}}).to_string();
                let status = if head.contains("Bearer demo-access\r\n") { "200 OK" } else { "401 Unauthorized" };
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
            }
        });
        address
    }

    #[test]
    fn a_finished_sign_in_connects_the_server_and_can_be_renewed() {
        let (f, address) = (fixture(), server());
        let mut store = store(&f);
        let sign_in = |token: &str| json!({"access": token, "client": {"id": "demo"}, "token": "http://127.0.0.1:9/token", "resource": address}).to_string();
        let body = connect_body(&address);
        let server = chosen(&body, store.catalog()).unwrap();
        // Without a sign-in service there is nothing to offer, so a key is asked for.
        let asks = connect_with(&mut store, &server, &body, &PathLookup).unwrap();
        assert_eq!((&asks["asks_sign_in"], &asks["sign_in_at"]), (&json!(true), &Value::Null));

        let done = finish(&f.state, &f.db, "owner", &mut store, What::New(body), Some(server), sign_in("demo-access")).unwrap();
        assert_eq!((&done["ok"], &done["app"]["groups"][0]["tools"][0]["name"]), (&json!(true), &json!("find_note")), "{done}");
        assert_eq!(done["app"]["groups"][0]["rule"], "ask", "Eva does not know this server");
        assert!(!done.to_string().contains("demo-access"), "{done}");
        let account = done["account"].as_str().unwrap().to_string();
        assert_eq!(store.account(&account).unwrap().enabled.eva, Some(true), "all agents can use it");

        let again = |store: &mut PluginStore<_>, token: &str| finish(&f.state, &f.db, "owner", store, What::Again { account: account.clone() }, None, sign_in(token)).unwrap();
        again(&mut store, "demo-old");
        assert_eq!(store.check_connection(&account, &PathLookup).unwrap_err(), Trouble::Ended);
        again(&mut store, "demo-access");
        assert!(store.check_connection(&account, &PathLookup).is_ok());
    }

    #[test]
    fn an_app_of_the_catalogue_is_connected_with_the_sign_in_under_its_own_name() {
        let (f, address) = (fixture(), server());
        let shipped = eva_plugins::DEFAULT_CATALOG_JSON.replace("https://mcp.notion.com/mcp", &address);
        let mut store = PluginStore::new(f.db.data_dir(), Catalog::from_json_str(&shipped).unwrap(), eva_plugins::MemoryVault::new());
        let sign_in = |token: &str| json!({"access": token, "client": {"id": "demo"}, "token": "http://127.0.0.1:9/token", "resource": address}).to_string();
        let body = connect_body("notion");
        let server = chosen(&body, store.catalog()).unwrap();
        assert_eq!(server.open_address(), Some(address.as_str()));
        let done = finish(&f.state, &f.db, "owner", &mut store, What::New(body), Some(server), sign_in("demo-access")).unwrap();
        assert_eq!((&done["ok"], &done["label"], &done["app"]["groups"][0]["rule"]), (&json!(true), &json!("Notion"), &json!("allow")), "{done}");
        let account = store.account(done["account"].as_str().unwrap()).unwrap();
        assert_eq!((account.service.as_str(), account.enabled.eva), ("notion", Some(true)), "all agents can use it");

        finish(&f.state, &f.db, "owner", &mut store, What::Again { account: account.id.clone() }, None, sign_in("demo-old")).unwrap();
        assert_eq!(store.check_connection(&account.id, &PathLookup).unwrap_err(), Trouble::Ended);
    }

    #[test]
    fn a_new_sign_in_takes_the_place_of_the_one_that_waits() {
        let now = Now::default();
        let wait = |id: &str| Waits { id: id.into(), stop: Arc::default(), result: None };
        let first = wait("one");
        let stopped = Arc::clone(&first.stop);
        now.set(Some(first));
        now.set(Some(wait("two")));
        assert!(stopped.load(Ordering::Acquire) && now.with("one", |_| ()).is_none() && now.with("two", |_| ()).is_some());
        let again: What = serde_json::from_value(json!({"account": "abcd000000000001"})).unwrap();
        assert!(matches!(again, What::Again { .. }));
        let new: What = serde_json::from_value(json!({"text": "https://example.com/mcp", "pick": 0, "label": "Demo"})).unwrap();
        assert!(matches!(new, What::New(_)));
    }
}

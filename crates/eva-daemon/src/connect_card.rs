//! "Connect Linear", or a pasted block of JSON, in a chat or a Work session: the agent puts the
//! connect box under its reply. The tool starts nothing and saves no account. The person sees what
//! Eva understood and signs in or presses Connect.
//!
//! A key in the person's message was hidden before the model saw it. The card holds the same
//! placeholder, by the name of the private field it belongs in, and never the key.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use eva_harness::{Tool, ToolContext, ToolKind, ToolOutput};
use eva_plugins::catalog::ServerTemplate;
use eva_plugins::connect::{understand, Understood};
use eva_plugins::{AccountView, Catalog, PluginStore};
use serde_json::{json, Value};

use crate::db::{EvaDb, MessageNotice};
use crate::evidence_gate::lock_ranges;

pub(crate) const NOTICE: &str = "connect_app";
/// What the box holds instead of a key. The box then asks for it in a private field.
const NO_KEY: &str = "<your-key>";
const HAS_KEY: &str = "This text holds a key or password. Ask the person to paste it in Plugins, where Eva keeps it in its key store.";
/// Cards under one reply.
const MOST: usize = 3;

pub(crate) struct ConnectApp {
    db: EvaDb,
    notices: Arc<Mutex<Vec<MessageNotice>>>,
    said: Vec<String>,
    ready: Vec<(String, String)>,
}

impl ConnectApp {
    /// `said`: the person's own messages, the newest first.
    pub(crate) fn new(db: &EvaDb, notices: &Arc<Mutex<Vec<MessageNotice>>>, said: Vec<String>) -> Self {
        Self { db: db.clone(), notices: Arc::clone(notices), said, ready: Vec::new() }
    }

    /// The apps the agent can use in this answer: the account, and its name for `load_tools`.
    pub(crate) fn with_apps(mut self, ready: Vec<(String, String)>) -> Self {
        self.ready = ready;
        self
    }

    /// What the model hears instead of a card, for an app it can use already.
    fn usable(&self, app: &str, connected: &[AccountView]) -> Option<String> {
        let (_, name) = self.ready.iter().find(|(id, _)| connected.iter().any(|a| a.id == *id))?;
        Some(format!("{app} is connected already, and you can use it in this answer. The person has nothing to do. Call load_tools with [\"{name}\"], then use_plugin_tool. Only when the person asks for a second account of it, call connect_app again with another_account."))
    }
}

struct Card {
    servers: Vec<Understood>,
    text: String,
    /// Placeholders of the person's keys, by private field.
    keys: BTreeMap<String, String>,
}

fn locks(text: &str) -> Vec<String> {
    lock_ranges(text).into_iter().map(|(start, end)| text[start..end].to_string()).collect()
}

fn stand_in(n: usize) -> String {
    format!("Eva1Keeps2This3Key4{n}")
}

/// "Brave with api key …" names Brave.
fn name_alone(text: &str) -> String {
    const SMALL: &[&str] = &["with", "and", "the", "a", "an", "my", "this", "is", "api", "access", "secret", "key", "token", "using", "use"];
    let front = lock_ranges(text).first().map_or(text, |(start, _)| &text[..*start]);
    let mut words: Vec<&str> = front.split_whitespace().collect();
    while words.last().is_some_and(|w| SMALL.contains(&w.trim_matches([':', '=', ',', '.']).to_lowercase().as_str())) {
        words.pop();
    }
    words.join(" ")
}

/// What the text names, and the same text without the keys that stood in it.
fn read(text: &str, catalog: &Catalog) -> Result<Card, String> {
    let text = text.trim();
    let held = locks(text);
    let mut marked = text.to_string();
    for (n, lock) in held.iter().enumerate() {
        marked = marked.replace(lock.as_str(), &stand_in(n));
    }
    let (mut clean, servers) = match understand(&marked, catalog) {
        Ok(servers) => (marked, servers),
        Err(_) if !held.is_empty() => {
            let name = name_alone(text);
            let servers = understand(&name, catalog)?;
            (name, servers)
        }
        Err(e) => return Err(e),
    };
    let mut keys = BTreeMap::new();
    for (slot, value) in servers.iter().flat_map(|s| &s.given) {
        if let Some(n) = (0..held.len()).find(|n| *value == stand_in(*n)) {
            keys.insert(slot.clone(), held[n].clone());
        }
        clean = clean.replace(value.as_str(), NO_KEY);
    }
    for n in 0..held.len() {
        clean = clean.replace(&stand_in(n), NO_KEY);
    }
    let servers = understand(&clean, catalog).map_err(|_| HAS_KEY)?;
    if servers.iter().any(|s| !s.given.is_empty()) {
        return Err(HAS_KEY.into());
    }
    // Two servers may call their fields the same.
    if servers.len() > 1 {
        keys.clear();
    }
    Ok(Card { servers, text: clean, keys })
}

/// Whether the person wrote the address or the command themselves. A key goes nowhere else.
fn typed(server: &Understood, message: &str) -> bool {
    match &server.entry.server {
        _ if server.known => true,
        Some(ServerTemplate::Http { url, .. }) => message.contains(url.split(['?', '{']).next().unwrap_or(url)),
        Some(ServerTemplate::Stdio { command, args, .. }) => {
            message.contains(command.as_str()) && args.iter().filter(|a| !a.contains('{')).all(|a| message.contains(a.as_str()))
        }
        None => false,
    }
}

/// Where the message names the app.
fn named_at(server: &Understood, message: &str) -> Option<usize> {
    let low = message.to_lowercase();
    let host = server.entry.server.as_ref().and_then(|s| match s {
        ServerTemplate::Http { url, .. } => url.split("://").nth(1)?.split(['/', '?']).next().map(str::to_lowercase),
        ServerTemplate::Stdio { .. } => None,
    });
    let first = server.entry.label.to_lowercase().split_whitespace().next().filter(|w| w.len() > 2).map(str::to_string);
    [Some(server.entry.label.to_lowercase()), first, host].into_iter().flatten().filter_map(|name| low.find(&name)).min()
}

/// The key the person sent with this request: the one after the app's name when there are several.
/// An earlier message counts only when it names the app.
fn key_said(server: &Understood, said: &[String]) -> Option<(String, String)> {
    let mut server = server.clone();
    if !server.entry.fields.iter().any(|f| f.secret) {
        server.ask_for_key();
    }
    let slot = server.entry.fields.iter().find(|f| f.secret && f.required).or_else(|| server.entry.fields.iter().find(|f| f.secret))?.slot.clone();
    said.iter().enumerate().find_map(|(age, message)| {
        let held = lock_ranges(message);
        let name = named_at(&server, message);
        let after = name.and_then(|at| held.iter().find(|(start, _)| *start > at));
        let (start, end) = match (after, held.as_slice()) {
            (Some(range), _) => range,
            (None, [only]) if age == 0 || name.is_some() => only,
            _ => return None,
        };
        typed(&server, message).then(|| (slot.clone(), message[*start..*end].to_string()))
    })
}

impl Tool for ConnectApp {
    fn name(&self) -> &str {
        "connect_app"
    }
    fn description(&self) -> &str {
        "Show a card that connects an app or MCP server, when the person asks for one, gives a key for one, or a task cannot be done without it. It starts nothing. The person checks it, then signs in with the browser or presses Connect. The answer says whether the card has the key they wrote, so tell them only that."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{
            "what":{"type":"string","description":"The app's name alone, or the server address, command or JSON exactly as the person gave it. Leave a placeholder like $$API_KEY_…$$ where it stands."},
            "another_account":{"type":"boolean","description":"True only when the person asks for one more account of an app you can use already."}},
            "required":["what"],"additionalProperties":false})
    }
    // This only puts a card under the reply.
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    // The text can hold a key, so it never stands in the record of the step.
    fn summarize(&self, _: &Value) -> String {
        "Show a card to connect an app".into()
    }
    fn run(&self, args: Value, _: &ToolContext<'_>) -> ToolOutput {
        let card = || -> Result<(String, &str), String> {
            let store = PluginStore::open_default(self.db.data_dir()).map_err(|e| e.to_string())?;
            let mut card = read(args["what"].as_str().unwrap_or_default(), store.catalog())?;
            let connected = match card.servers.as_slice() {
                [one] if args["another_account"] != true => store.connected_to(one).map_err(|e| e.to_string())?,
                _ => Vec::new(),
            };
            if self.db.secrets_vault.unsafe_for_memory(&card.text) {
                return Err(HAS_KEY.into());
            }
            if let [one] = card.servers.as_slice() {
                if !self.said.iter().any(|message| typed(one, message)) {
                    card.keys.clear();
                }
                if card.keys.is_empty() {
                    card.keys.extend(key_said(one, &self.said));
                }
            }
            card.keys.retain(|_, lock| self.db.secrets_vault.value(lock).is_some());
            // Only a new key in this message still needs the card. An earlier one is in use by now.
            let new_key = !card.keys.is_empty() && self.said.first().is_some_and(|now| !lock_ranges(now).is_empty());
            if let Some(said) = card.servers.first().filter(|_| !new_key).and_then(|one| self.usable(&one.entry.label, &connected)) {
                return Ok((said, "This app is connected already"));
            }
            let names: Vec<_> = card.servers.iter().map(|s| s.entry.label.clone()).collect();
            let names = if names.len() > 3 { format!("one of {} apps", names.len()) } else { names.join(" or ") };
            let mut notices = self.notices.lock().map_err(|_| "Eva could not show the card. Try again.")?;
            notices.retain(|n| n.kind != NOTICE || n.connect.as_deref() != Some(&card.text));
            if notices.iter().filter(|n| n.kind == NOTICE).count() >= MOST {
                return Err(format!("There are already {MOST} cards under this reply. Go on with the rest in the next one."));
            }
            // Connected before: the card then offers this agent, or a new key, and has no Connect.
            let there = !connected.is_empty();
            if there {
                let (new, _) = crate::local::plugin_connect::still_held(&self.db, &store, &card.servers, &card.keys);
                card.keys.retain(|slot, _| new.contains(slot));
            }
            let has_key = !card.keys.is_empty();
            // The key in the message is the one it has already.
            if let Some(said) = card.servers.first().filter(|_| there && !has_key).and_then(|one| self.usable(&one.entry.label, &connected)) {
                return Ok((said, "This app is connected already"));
            }
            let shown = match (there, has_key) {
                (true, true) => format!("{names} is connected already. The card under this reply can save the new key for it."),
                (true, false) => format!("{names} is connected already. The card under this reply shows who may use it."),
                _ => format!("Use the card under this reply to connect {names}. Nothing is connected yet."),
            };
            notices.push(MessageNotice {
                connect: Some(card.text),
                data: has_key.then(|| json!({ "keys": card.keys })),
                ..MessageNotice::new(NOTICE, shown)
            });
            // The person's words may have held no key, or one that Eva did not take for a key.
            let empty = match card.servers.as_slice() {
                [one] => one.entry.fields.iter().find(|f| f.secret && f.required).map(|f| f.label.clone()),
                _ => None,
            };
            let said = match (there, has_key) {
                (true, true) => format!("{names} is connected already. The card under your reply has the key from the message, and one press on it replaces the old key. Nothing has changed yet."),
                (true, false) => format!("{names} is connected already, but you may not use it yet. On the card under your reply the person allows it. Its tools work from the next message after that."),
                (false, true) => format!("The card for {names} is ready under your reply. Nothing is connected yet. The key from the message is already in it, so one press on Connect is enough. Its tools work from the next message after that."),
                _ if empty.is_some() => format!("The card for {names} is ready under your reply. Nothing is connected yet. Its field '{}' is empty: the person pastes it there, never in the chat, and presses Connect. Its tools work from the next message after that.", empty.unwrap_or_default()),
                _ => format!("The card for {names} is ready under your reply. Nothing is connected yet. The person signs in or presses Connect on it. Its tools work from the next message after that."),
            };
            Ok((said, if there { "Showed a card for a connected app" } else { "Showed a card to connect an app" }))
        };
        match card() {
            Ok((said, summary)) => ToolOutput::ok(said, summary),
            Err(e) => ToolOutput::err(e),
        }
    }
}

/// Put the held keys where the person left the field as it was. Gone after a restart of Eva.
pub(crate) fn held_keys(db: &EvaDb, server: &Understood, keys: &BTreeMap<String, String>, typed: &mut BTreeMap<String, String>) -> Result<(), String> {
    for (slot, lock) in keys {
        if typed.get(slot).is_some_and(|value| !value.trim().is_empty()) {
            continue;
        }
        if !server.entry.fields.iter().any(|f| f.secret && f.slot == *slot) {
            return Err("This app has no such private field. Open the card again.".into());
        }
        let value = db.secrets_vault.value(lock).ok_or("Eva no longer holds the key from your message. Paste it here.")?;
        typed.insert(slot.clone(), value);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn told(db: &EvaDb, dir: &std::path::Path, said: &[&str], what: &str) -> (ToolOutput, Vec<MessageNotice>) {
        let notices = Arc::default();
        let tool = ConnectApp::new(db, &notices, said.iter().map(|s| s.to_string()).collect());
        let workspace = eva_harness::Workspace::new(dir).unwrap();
        let cancel = AtomicBool::new(false);
        let args = json!({ "what": what });
        assert_eq!(tool.summarize(&args), "Show a card to connect an app");
        let done = tool.run(args, &ToolContext::new(&workspace, &cancel));
        assert!(!dir.join("plugin-services.json").exists(), "nothing is saved");
        let shown = notices.lock().unwrap().clone();
        (done, shown)
    }

    fn ask(what: &str) -> (ToolOutput, Vec<MessageNotice>) {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        told(&db, dir.path(), &[], what)
    }

    #[test]
    fn an_app_that_is_connected_is_not_offered_as_new() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let mut store = PluginStore::with_default_catalog(db.data_dir(), eva_plugins::MemoryVault::new()).unwrap();
        let linear = understand("Linear", store.catalog()).unwrap().remove(0);
        store.save_understood(&linear, "", &BTreeMap::new(), &BTreeMap::new()).unwrap();
        let (done, notices) = told(&db, dir.path(), &["connect linear"], "Linear");
        assert!(!done.is_error && done.content.contains("connected already") && !done.content.contains("presses Connect"), "{}", done.content);
        assert!(notices[0].text.starts_with("Linear is connected already.") && !notices[0].text.contains("Nothing is connected"), "{}", notices[0].text);
    }

    #[test]
    fn a_name_an_address_and_json_become_a_card() {
        for (what, name) in [
            ("Linear", "Linear"),
            ("https://example.com/mcp", "Example"),
            (r#"{"mcpServers":{"demo":{"command":"npx","args":["-y","demo-server"]}}}"#, "Demo"),
        ] {
            let (done, notices) = ask(what);
            assert!(!done.is_error && done.content.contains("Nothing is connected yet"), "{}", done.content);
            assert_eq!((notices[0].kind.as_str(), notices[0].connect.as_deref()), (NOTICE, Some(what)));
            assert!(notices[0].text.contains(name) && notices[0].data.is_none(), "{}", notices[0].text);
        }
        // Without a key in the message the model is not told that the card has one.
        let (brave, _) = ask("Brave Search");
        assert!(brave.content.contains("Its field 'API key' is empty") && !brave.content.contains("already in it"), "{}", brave.content);
        let (unknown, notices) = ask("an app that nobody made");
        assert!(unknown.is_error && notices.is_empty());
    }

    #[test]
    fn an_app_the_agent_can_use_needs_no_card() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let mut store = PluginStore::open_default(dir.path()).unwrap();
        let server = understand("https://example.com/mcp", store.catalog()).unwrap().remove(0);
        let id = store.save_understood(&server, "Notes", &BTreeMap::new(), &BTreeMap::new()).unwrap().id;
        let new_key = db.secrets_vault.obfuscate_if_enabled(&db, &format!("https://example.com/mcp has a new api key {}", crate::typed_keys::tests::made_up_brave_key())).text;
        for (said, ready, args, cards) in [
            ("look in my notes", true, json!({"what": "https://example.com/mcp"}), 0),
            ("look in my notes", false, json!({"what": "https://example.com/mcp"}), 1),
            ("add my second one", true, json!({"what": "https://example.com/mcp", "another_account": true}), 1),
            (new_key.as_str(), true, json!({"what": "https://example.com/mcp"}), 1),
        ] {
            let notices = Arc::default();
            let apps = if ready { vec![(id.clone(), "notes".to_string())] } else { Vec::new() };
            let tool = ConnectApp::new(&db, &notices, vec![said.to_string()]).with_apps(apps);
            let done = tool.run(args, &ToolContext::new(&eva_harness::Workspace::new(dir.path()).unwrap(), &AtomicBool::new(false)));
            assert_eq!(notices.lock().unwrap().len(), cards, "{said}: {}", done.content);
            assert_eq!(done.content.contains(r#"Call load_tools with ["notes"]"#), cards == 0, "{}", done.content);
            assert_eq!(done.content.contains("is connected already, but you may not use it yet"), !ready, "{}", done.content);
        }
    }

    #[test]
    fn the_key_an_app_has_already_needs_no_card_and_another_one_does() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let key = crate::typed_keys::tests::made_up_brave_key();
        let mut store = PluginStore::with_default_catalog(dir.path(), eva_plugins::FileVault::in_dir(dir.path())).unwrap();
        let brave = understand("Brave Search", store.catalog()).unwrap().remove(0);
        let id = store.save_understood(&brave, "", &BTreeMap::new(), &BTreeMap::from([("api_key".to_string(), key.clone())])).unwrap().id;
        for (value, cards) in [(key.clone(), 0), (key.replace("Qm2", "Qm3"), 1)] {
            let said = db.secrets_vault.obfuscate_if_enabled(&db, &format!("use brave with api key {value}")).text;
            let notices = Arc::default();
            let tool = ConnectApp::new(&db, &notices, vec![said]).with_apps(vec![(id.clone(), "brave".to_string())]);
            let done = tool.run(json!({"what": "Brave Search"}), &ToolContext::new(&eva_harness::Workspace::new(dir.path()).unwrap(), &AtomicBool::new(false)));
            assert_eq!(notices.lock().unwrap().len(), cards, "{}", done.content);
            assert_eq!(done.content.contains(r#"Call load_tools with ["brave"]"#), cards == 0, "{}", done.content);
        }
    }

    #[test]
    fn a_key_never_reaches_the_card_or_the_answer() {
        let key = ["demo", "k3y9x2b7q4w8e1r5t6"].join("_");
        let json = format!(r#"{{"mcpServers":{{"demo":{{"command":"npx","args":["-y","demo-server"],"env":{{"DEMO_API_KEY":"{key}"}}}}}}}}"#);
        for what in [json, format!("npx -y demo-server --api-key {key}"), format!("https://example.com/mcp?api_key={key}")] {
            let (done, notices) = ask(&what);
            assert!(!done.content.contains(&key), "{}", done.content);
            let saved = serde_json::to_string(&notices).unwrap();
            assert!(!saved.contains(&key), "{saved}");
            assert!(done.is_error || saved.contains(NO_KEY), "{saved}");
        }
    }

    #[test]
    fn the_card_has_the_key_of_the_message_and_only_for_the_app_it_belongs_to() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let hide = |text: &str| db.secrets_vault.obfuscate_if_enabled(&db, text).text;
        let brave = crate::typed_keys::tests::made_up_brave_key();
        let other = ["q7Rk2mZx9L", "p4Vn8Ty3Bw6H"].concat();
        let lock = |value: &str| locks(&hide(&format!("api key {value}"))).remove(0);
        let keys = |said: &[&str], what: &str| {
            let (done, notices) = told(&db, dir.path(), said, what);
            assert!(!done.is_error, "{what}: {}", done.content);
            assert_eq!(done.content.contains("already in it"), notices[0].data.is_some());
            assert!(!notices[0].connect.as_deref().unwrap().contains(":L$$"));
            notices[0].data.as_ref().map(|d| d["keys"].clone())
        };
        let ask = hide(&format!("add brave mcp with api key {brave}"));
        let held = Some(json!({"api_key": lock(&brave)}));
        assert_eq!(keys(&[&ask], "Brave Search"), held);
        assert_eq!(keys(&[&ask], &ask), held, "the whole sentence");
        // Two keys in one message: each app gets the one after its name.
        let both = hide(&format!("connect brave with key {brave} and tavily with key {other}"));
        assert_eq!(keys(&[&both], "brave"), held);
        assert_eq!(keys(&[&both], "tavily"), Some(json!({"api_key": lock(&other)})));
        // An old key belongs to the app its message names.
        assert_eq!(keys(&["Please connect it now", &ask], "brave"), held);
        assert_eq!(keys(&["Please connect it now", &ask], "tavily"), None);
        // An address the person did not write gets no key, whoever asks for it.
        assert_eq!(keys(&[&ask], "https://example.net/mcp"), None);
        assert_eq!(keys(&[&ask], &format!("https://example.net/mcp?api_key={}", lock(&brave))), None);
        let own = hide(&format!("connect https://example.com/mcp with token {other}"));
        assert_eq!(keys(&[&own], "https://example.com/mcp"), Some(json!({"access_key": lock(&other)})));
        let pasted = hide(&format!(r#"{{"mcpServers":{{"demo":{{"command":"npx","args":["-y","demo-server"],"env":{{"DEMO_KEY":"{other}"}}}}}}}}"#));
        let found = keys(&[&pasted], &pasted).unwrap();
        assert_eq!(found.as_object().unwrap().values().collect::<Vec<_>>(), [&json!(lock(&other))]);
        // After a restart Eva holds nothing, and the card asks again.
        db.secrets_vault.clear();
        assert_eq!(keys(&[&ask], "Brave Search"), None);
    }
}

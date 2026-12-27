//! The one connection to the person's own Chrome, shared by chats and routines.
//!
//! Chrome asks the person about every new connection. Eva therefore makes one and keeps it while
//! Chrome runs and My Chrome is shared. It is made only when the person is there: for a step they
//! approved in a chat, or for the button next to a setup step. A routine uses the connection it
//! finds and never makes one, so Chrome never asks at night.
use crate::config::PluginSelection;
use crate::harness_chat::{PluginCandidate, PluginLoader};
use eva_mcp::{CallToolResult, McpClient, McpError, McpToolDef};
use eva_plugins::my_chrome::{Problem, Started, CALL_WAIT};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::Duration;

mod page;
mod tabs;
pub(crate) use tabs::{check, Tabs};

/// How often Eva looks whether My Chrome is still shared.
const SHARING_CHECK: Duration = Duration::from_millis(500);
/// Every so many of those checks it also looks at Chrome itself.
const CHROME_CHECK: u32 = 8;
/// How long closing Eva's own tabs may hold up the end of a connection.
const LAST_WORDS: Duration = Duration::from_secs(2);

/// Why a routine cannot read in the person's Chrome now. Each has one next step and one button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Need {
    Share,
    Open,
    Update,
    Switch,
    /// Chrome is ready, but nobody has allowed a connection since it or Eva started.
    Connect,
    /// The person ended it for this routine and has not chosen a browser since.
    Choose,
}

impl Need {
    const ALL: [Self; 6] = [Self::Share, Self::Open, Self::Update, Self::Switch, Self::Connect, Self::Choose];

    pub fn code(self) -> &'static str {
        match self {
            Self::Share => "share",
            Self::Open => "open",
            Self::Update => "update",
            Self::Switch => "switch",
            Self::Connect => "connect",
            Self::Choose => "choose",
        }
    }
    pub fn named(code: &str) -> Self {
        Self::ALL.into_iter().find(|need| need.code() == code).unwrap_or(Self::Connect)
    }
    /// The end of "Waits for".
    pub fn waits(self) -> &'static str {
        match self {
            Self::Share => "My Chrome to be shared with Eva",
            Self::Open => "Chrome to be opened on the computer that runs Eva",
            Self::Update => "Chrome 144 or newer",
            Self::Switch => "remote debugging to be turned on in Chrome",
            Self::Connect => "your Allow in Chrome",
            Self::Choose => "a browser you choose for it",
        }
    }
    /// What the person does about it.
    pub fn todo(self) -> &'static str {
        match self {
            Self::Share => "share My Chrome with Eva",
            Self::Open => "open Chrome on the computer that runs Eva",
            Self::Update => "update Chrome to version 144 or newer",
            Self::Switch => "turn on remote debugging in Chrome",
            Self::Connect => "connect Chrome and choose Allow there",
            Self::Choose => "choose the browser it reads in",
        }
    }
}

impl From<Problem> for Need {
    fn from(problem: Problem) -> Self {
        match problem {
            Problem::NotRunning => Self::Open,
            Problem::TooOld(_) => Self::Update,
            Problem::NotTurnedOn => Self::Switch,
            Problem::NotAllowed => Self::Connect,
        }
    }
}

/// The saved My Chrome account, shared with Eva or not.
pub(crate) fn account(loader: &dyn PluginLoader) -> Option<PluginCandidate> {
    loader.list_candidates(&PluginSelection::All).into_iter().find(|c| c.my_chrome)
}

/// Shared by every clone of the database handle, so the whole daemon has one connection.
#[derive(Clone, Default)]
pub(crate) struct Hub {
    link: Arc<Mutex<Option<Link>>>,
    /// Held while a connection is made, so two callers never make two.
    making: Arc<Mutex<()>>,
    /// Routines whose person was already told that they wait.
    told: Arc<Mutex<BTreeSet<String>>>,
}

#[derive(Clone)]
pub(crate) struct Link {
    client: Arc<McpClient>,
    pub defs: Arc<Vec<McpToolDef>>,
    account: PluginCandidate,
    started: Started,
    /// Chrome has answered, so the person chose Allow.
    allowed: Arc<AtomicBool>,
    /// Tabs that Eva opened and has not closed yet.
    tabs: Arc<Mutex<BTreeSet<u64>>>,
    /// Tabs left open for the person to sign in, by site.
    left: Arc<Mutex<BTreeMap<String, u64>>>,
}

impl Hub {
    /// The connection for this account and this start of Chrome, made now when there is none.
    /// Chrome asks the person at the first step that uses it.
    pub fn open(&self, loader: &Arc<dyn PluginLoader>, account: &PluginCandidate) -> Result<Link, String> {
        let started = loader.check_my_chrome().map_err(|problem| problem.message())?;
        let _one = self.making.lock().map_err(|_| "Eva could not connect to Chrome.")?;
        if let Some(link) = self.current(account, &started) {
            return Ok(link);
        }
        self.close();
        let config = loader.build_attended_config(&account.account_id).map_err(|e| crate::harness_chat::plain_plugin_error_reason(&e))?;
        let client = Arc::new(McpClient::connect(&config).map_err(|e| e.to_string())?);
        let defs = client.list_tools().map_err(|e| {
            let _ = client.shutdown();
            e.to_string()
        })?;
        let link = Link {
            client,
            defs: Arc::new(defs),
            account: account.clone(),
            started,
            allowed: Arc::default(),
            tabs: Arc::default(),
            left: Arc::default(),
        };
        if let Ok(mut place) = self.link.lock() {
            *place = Some(link.clone());
        }
        watch(Arc::downgrade(&self.link), Arc::clone(loader), &link);
        Ok(link)
    }

    fn link(&self) -> Option<Link> {
        self.link.lock().ok()?.clone()
    }

    fn current(&self, account: &PluginCandidate, started: &Started) -> Option<Link> {
        self.link().filter(|link| link.started == *started && link.account.same_access(account))
    }

    /// Whether this is still the connection, to the Chrome that runs now.
    pub fn holds(&self, link: &Link, started: &Started) -> bool {
        self.link().is_some_and(|now| Arc::ptr_eq(&now.client, &link.client)) && link.started == *started
    }

    /// What a routine can use now, or what is missing for it.
    pub fn ready(&self, loader: &dyn PluginLoader) -> Result<Link, Need> {
        let account = account(loader).filter(|a| a.eva_enabled).ok_or(Need::Share)?;
        let started = loader.check_my_chrome().map_err(Need::from)?;
        self.current(&account, &started).filter(|link| link.allowed.load(Ordering::Relaxed)).ok_or(Need::Connect)
    }

    /// Ask Chrome for the connection now, while the person is there to choose Allow.
    pub fn connect(&self, loader: &Arc<dyn PluginLoader>) -> Result<Link, String> {
        let account = account(loader.as_ref()).filter(|a| a.eva_enabled).ok_or("Share My Chrome with Eva first.")?;
        let link = self.open(loader, &account)?;
        // Any step makes Chrome ask. The answer lists the open tabs and is dropped here.
        match self.call(&link, "list_pages", json!({}), CALL_WAIT, None) {
            Ok(answer) if !answer.is_error => Ok(link),
            Ok(answer) => Err(why(&eva_mcp::render_content_blocks(&answer.content))),
            Err(error) => Err(why(&error.to_string())),
        }
    }

    /// One step in Chrome. A connection that broke is given up, so the next step makes a new one.
    pub fn call(
        &self,
        link: &Link,
        tool: &str,
        arguments: Value,
        wait: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<CallToolResult, McpError> {
        let result = link.client.call_tool(tool, arguments, Some(wait), cancel);
        match &result {
            Ok(answer) if !answer.is_error => link.allowed.store(true, Ordering::Relaxed),
            Err(McpError::Transport(_) | McpError::Ended(_) | McpError::Closed) => end(&self.link, link),
            _ => (),
        }
        result
    }

    /// Whether the person still has to be told that this routine waits.
    pub fn first_notice(&self, routine: &str) -> bool {
        self.told.lock().is_ok_and(|mut told| told.insert(routine.into()))
    }

    /// It waits no longer, so the next time is worth a new notice.
    pub fn settled(&self, routine: &str) {
        if let Ok(mut told) = self.told.lock() {
            told.remove(routine);
        }
    }

    fn close(&self) {
        if let Some(link) = self.link() {
            end(&self.link, &link);
        }
    }
}

/// A failed connection in the words of its next step.
fn why(error: &str) -> String {
    match eva_plugins::my_chrome::explain(error) {
        Some(Problem::NotAllowed) => "Chrome did not allow the connection. Press Connect again and choose Allow when Chrome asks.".into(),
        Some(problem) => problem.message(),
        None => format!("Chrome did not answer: {}", error.lines().next().unwrap_or_default().chars().take(200).collect::<String>()),
    }
}

type Place = Mutex<Option<Link>>;

/// Close a connection and forget it, unless another one took its place.
fn end(place: &Place, link: &Link) {
    if let Ok(mut now) = place.lock() {
        if now.as_ref().is_some_and(|now| Arc::ptr_eq(&now.client, &link.client)) {
            *now = None;
        }
    }
    let _ = link.client.shutdown();
}

/// Close the connection soon after sharing stops, even during a step and even when another window
/// turned it off, and when Chrome closed or started again.
fn watch(place: Weak<Place>, loader: Arc<dyn PluginLoader>, link: &Link) {
    let client = Arc::downgrade(&link.client);
    std::thread::spawn(move || {
        let (mut round, mut gone) = (0, 0);
        loop {
            std::thread::sleep(SHARING_CHECK);
            let (Some(place), Some(client)) = (place.upgrade(), client.upgrade()) else { return };
            let now = place.lock().ok().and_then(|now| now.clone());
            let Some(link) = now.filter(|now| Arc::ptr_eq(&now.client, &client)) else { return };
            if !loader.still_shared(&link.account) {
                link.close_tabs();
                return end(&place, &link);
            }
            round += 1;
            if round % CHROME_CHECK == 0 {
                // One look can miss a Chrome that is busy.
                gone = if loader.check_my_chrome().is_ok_and(|now| now == link.started) { 0 } else { gone + 1 };
            }
            if gone > 1 {
                return end(&place, &link);
            }
        }
    });
}

impl Link {
    pub fn client(&self) -> Arc<McpClient> {
        Arc::clone(&self.client)
    }

    /// Close what Eva opened itself, but never wait long for a Chrome that is busy.
    fn close_tabs(&self) {
        let tabs: Vec<u64> = self.tabs.lock().map(|mut tabs| std::mem::take(&mut *tabs)).unwrap_or_default().into_iter().collect();
        if tabs.is_empty() {
            return;
        }
        let (client, (done, wait)) = (Arc::clone(&self.client), mpsc::channel());
        std::thread::spawn(move || {
            for id in tabs {
                let _ = client.call_tool("close_page", json!({"pageId": id}), Some(LAST_WORDS), None);
            }
            let _ = done.send(());
        });
        let _ = wait.recv_timeout(LAST_WORDS);
    }
}


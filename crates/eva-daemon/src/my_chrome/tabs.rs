//! A tab of Eva's own in the person's Chrome.
//!
//! It opens behind the tab the person looks at, loads an address and gives its text. Nothing here
//! clicks, types, sends, runs a script or takes a picture. The server answers some steps with a
//! list of every open tab. Only the number of Eva's own tab is taken from it, and nothing else of
//! it leaves this file.
use super::{page, Hub, Link, LAST_WORDS};
use crate::agent_screen::sites::{self, Pages};
use crate::custom_routines::{self, Browser};
use crate::db::EvaDb;
use crate::harness_chat::PluginLoader;
use eva_mcp::{render_content_blocks, CallToolResult};
use serde_json::{json, Value};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const EMPTY: &str = "about:blank";
/// How long a page may take to load. What it shows by then is read.
const LOAD: Duration = Duration::from_secs(15);
const STEP: Duration = Duration::from_secs(30);
const LOST: &str = "The connection to Chrome ended.";
const GONE: &str = "No page found";
const LAST_TAB: &str = "The last open page cannot be closed";

const UNSHARED: &str = "My Chrome is no longer shared with Eva.";
const ENDED: &str = "This routine may no longer read in your Chrome.";
const NOT_THIS_AGENT: &str = "This agent may not use My Chrome. Allow it under Skills & apps in Agents.";

/// Whether the person still allows this. Asked before and after every step.
type Allowed = Box<dyn Fn() -> Result<(), String> + Send + Sync>;

pub(crate) struct Tabs {
    hub: Hub,
    link: Link,
    allowed: Allowed,
    tab: Mutex<Option<u64>>,
}

impl Tabs {
    fn new(hub: &Hub, link: Link, allowed: Allowed) -> Self {
        Self { hub: hub.clone(), link, allowed, tab: Mutex::default() }
    }

    /// A tab for one routine, as long as My Chrome is shared and the person's choice for this
    /// routine stands. It uses the connection that is there and never asks Chrome for one.
    pub fn for_routine(db: &EvaDb, loader: &Arc<dyn PluginLoader>, routine: &str) -> Result<Self, String> {
        let link = db.chrome.ready(loader.as_ref()).map_err(|need| format!("This routine waits for {}.", need.waits()))?;
        let (account, db_, loader, routine) = (link.account.clone(), db.clone(), Arc::clone(loader), routine.to_owned());
        let allowed = move || {
            if !loader.still_shared(&account) {
                return Err(UNSHARED.to_owned());
            }
            let now = custom_routines::get_record(&db_, &routine)?.filter(|rec| rec.browser == Browser::MyChrome).ok_or(ENDED)?;
            // The person can limit an agent to a few apps. That counts here as well.
            let agent = crate::agent_spaces::load(&db_, &now.agent)?;
            match agent.and_then(|agent| agent.options.tools) {
                Some(apps) if !apps.accounts.contains(&account.account_id) => Err(NOT_THIS_AGENT.into()),
                _ => Ok(()),
            }
        };
        allowed()?;
        Ok(Self::new(&db.chrome, link, Box::new(allowed)))
    }

    fn step(&self, tool: &str, arguments: Value) -> Result<CallToolResult, String> {
        (self.allowed)()?;
        if !self.hub.link().is_some_and(|now| Arc::ptr_eq(&now.client, &self.link.client)) {
            return Err(LOST.into());
        }
        let answer = self.hub.call(&self.link, tool, arguments, STEP, None).map_err(|error| match error {
            eva_mcp::McpError::Timeout { .. } => "Chrome did not answer in time.".to_owned(),
            _ => LOST.to_owned(),
        })?;
        // It may have been taken back while Chrome worked. Then nothing of this is used.
        (self.allowed)()?;
        Ok(answer)
    }

    fn own(&self) -> Option<u64> {
        *self.tab.lock().ok()?
    }

    /// An empty tab first, so its number is known before a page can fail to load.
    fn new_tab(&self) -> Result<u64, String> {
        let answer = self.step("new_page", json!({"url": EMPTY, "background": true}))?;
        let pages = answer.structured.as_ref().and_then(|s| s["pages"].as_array());
        let id = pages
            .and_then(|pages| pages.iter().find(|page| page["selected"] == true && page["url"] == EMPTY))
            .and_then(|page| page["id"].as_u64())
            .filter(|_| !answer.is_error)
            .ok_or("Chrome did not open a tab for Eva.")?;
        self.keep(Some(id));
        Ok(id)
    }

    fn keep(&self, id: Option<u64>) {
        if let Ok(mut tab) = self.tab.lock() {
            let old = std::mem::replace(&mut *tab, id);
            if let Ok(mut all) = self.link.tabs.lock() {
                old.iter().for_each(|id| {
                    all.remove(id);
                });
                all.extend(id);
            }
        }
    }

    fn close(&self) {
        let Some(id) = self.own() else { return };
        self.keep(None);
        let step = |tool: &str, arguments: Value| self.link.client.call_tool(tool, arguments, Some(LAST_WORDS), None);
        let answer = step("close_page", json!({"pageId": id}));
        // Chrome keeps its last tab. It shall not go on showing what a routine read.
        if answer.is_ok_and(|answer| render_content_blocks(&answer.content).contains(LAST_TAB)) {
            let _ = step("navigate_page", json!({"pageId": id, "type": "url", "url": EMPTY}));
        }
    }

    /// Leave the tab to the person, in front of them, so they can sign in there.
    fn leave(&self, site: &str) {
        let Some(id) = self.own() else { return };
        self.keep(None);
        if let Ok(mut left) = self.link.left.lock() {
            left.insert(site.into(), id);
        }
        self.show(id);
    }

    fn show(&self, id: u64) -> bool {
        self.step("select_page", json!({"pageId": id, "bringToFront": true})).is_ok_and(|answer| !answer.is_error)
    }
}

impl Pages for Tabs {
    fn open(&self, address: &str) -> Result<(), String> {
        let go = |id: u64| {
            let load = LOAD.as_millis() as u64;
            self.step("navigate_page", json!({"pageId": id, "type": "url", "url": address, "timeout": load}))
        };
        let known = self.own();
        let mut answer = go(known.map_or_else(|| self.new_tab(), Ok)?)?;
        // The person may close Eva's tab. The next page gets a new one.
        if answer.is_error && known.is_some() {
            self.keep(None);
            answer = go(self.new_tab()?)?;
        }
        if answer.is_error {
            return Err("Chrome could not open that page.".into());
        }
        Ok(())
    }

    /// Opening already waited for the page.
    fn wait(&self, _cancel: &AtomicBool) -> Result<(), String> {
        Ok(())
    }

    fn read(&self) -> Result<Option<Value>, String> {
        let id = self.own().ok_or("No page is open yet. Open one of the listed sites first.")?;
        let answer = self.step("take_snapshot", json!({"pageId": id}))?;
        let found = answer.structured.unwrap_or_default();
        if !found["dialog"].is_null() {
            return Err("The page asks a question in a window of its own. Eva does not answer it.".into());
        }
        if answer.is_error {
            let gone = render_content_blocks(&answer.content).contains(GONE);
            return if gone { Err("The tab was closed in Chrome.".into()) } else { Ok(None) };
        }
        let address = found["snapshot"]["url"].as_str().unwrap_or(EMPTY);
        if address.starts_with("chrome-error:") {
            return Err("Chrome could not reach the site.".into());
        }
        Ok(if address == EMPTY { None } else { page::read(&found["snapshot"]) })
    }
}

impl Drop for Tabs {
    fn drop(&mut self) {
        self.close();
    }
}

/// What a site showed: its state in the words of `sites`, and a note for the person.
pub(crate) type Seen = (&'static str, String);

/// Open each site in the person's Chrome and see whether it still asks for a sign-in. A person has
/// just pressed the button for it, so a site that needs them stays open in front of them.
pub(crate) fn check(tabs: &Tabs, all: &[(String, String)]) -> Vec<Seen> {
    let end = Instant::now() + sites::TOTAL;
    let until = || end.min(Instant::now() + sites::PATIENCE);
    let judge = |site: &str, page: Result<Value, String>| match page {
        Ok(page) => sites::verdict(site, &page),
        Err(why) => (sites::UNKNOWN, why),
    };
    all.iter()
        .map(|(site, address)| {
            // They may have signed in where Eva left the site open.
            let left = tabs.link.left.lock().ok().and_then(|left| left.get(site).copied());
            let seen = judge(site, sites::look(tabs, address, until()));
            if seen.0 == sites::SIGNED_IN {
                if let Ok(mut left) = tabs.link.left.lock() {
                    left.remove(site);
                }
                tabs.close();
            } else if left.is_some_and(|id| tabs.show(id)) {
                tabs.close();
            } else {
                tabs.leave(site);
            }
            seen
        })
        .collect()
}

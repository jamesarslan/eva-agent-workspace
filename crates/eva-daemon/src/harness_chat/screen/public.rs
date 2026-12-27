//! Public pages the agent may open without a question. The address goes through the same check as
//! `read_page`. Unlike `read_page` this browser can be signed in, so an address that looks like it
//! does something asks as before, and a page that moves to a private address is closed unread.
use super::{host, risk, Plan, ScreenTool};
use crate::agent_screen::Action;
use eva_webtools::HostResolver;
use eva_worklevel::WorkLevel;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub(super) struct PublicPages {
    resolver: Arc<dyn HostResolver + Send + Sync>,
    /// The agent came to the open page without a question.
    unasked: AtomicBool,
}
impl PublicPages {
    pub fn new(resolver: Arc<dyn HostResolver + Send + Sync>) -> Self {
        Self { resolver, unasked: AtomicBool::new(false) }
    }
    /// Whether an address leads to the public internet.
    fn leads_to(&self, address: &str) -> bool {
        eva_webtools::validate_url(address, &[], self.resolver.as_ref()).is_ok()
    }
    pub fn came(&self, unasked: bool) {
        self.unasked.store(unasked, Ordering::Relaxed);
    }
}

impl ScreenTool {
    /// Whether this step only shows a public page and needs no question.
    pub(super) fn only_shows_a_page(&self, plan: &Plan) -> bool {
        let address = match plan.action.op.as_str() {
            "open" => plan.action.url.clone(),
            "back" => self.act("past", 0, 0).unwrap_or_default()["href"].as_str().unwrap_or("").to_owned(),
            _ => return false,
        };
        let db = &self.approvals.db;
        eva_worklevel::current_level(&db.data_dir()) != WorkLevel::Safe
            && !db.secrets_vault.unsafe_for_memory(&address)
            && url::Url::parse(&address).is_ok_and(|url| risk::plain_page(&url))
            && self.public.leads_to(&address)
    }

    /// Close a page that moved to a private address after it was opened without a question.
    pub(super) fn left(&self, page: &serde_json::Value) -> Option<String> {
        let site = page["site"].as_str().unwrap_or("");
        if site.is_empty() || !self.public.unasked.load(Ordering::Relaxed) || self.public.leads_to(site) {
            return None;
        }
        let tab = page["id"].as_str().unwrap_or("").to_owned();
        let _ = self.control.act(&Action { tab, ..Action::browser("close", "") });
        self.public.came(false);
        Some(format!(
            "The page moved to {}, which is not a public address. Eva closed it and read nothing. Tell the person if you need it.",
            host(site)
        ))
    }
}

//! An app that says no to its key. The person gets one sentence that says which app it was, with a
//! button that changes the key, and the model hears not to look for another way.
use super::*;
use eva_plugins::connect::{about_the_key, No};

impl PluginSession {
    /// The answer to a call the app refused because of its key. The person gets one card per app and turn.
    pub(super) fn refused_key(&self, account: &PluginCandidate, error: &str) -> Option<ToolOutput> {
        let no = about_the_key(error).filter(|_| account.with_key)?;
        let app = &account.plugin_name;
        let (summary, more) = match no {
            No::Key => (format!("{app} refused the key"), ""),
            No::Maybe => (format!("{app} did not allow this"), " The key may be wrong, or it may not cover this."),
        };
        if self.failed_notices.lock().is_ok_and(|mut told| told.insert(format!("key:{}", account.key))) {
            let data = json!({"account": account.account_id, "app": app, "said": format!("{summary}.{more}")});
            push_notice(&self.notices, MessageNotice::card("key_refused", format!("{summary}.{more} Change the key in Plugins, under {app}."), data));
        }
        let answered = if no == No::Maybe { format!(" It answered: {error}") } else { String::new() };
        // A routine has no answer with a card under it.
        let button = if !matches!(self.asks, Asks::Nobody { .. }) { " with the button \"Change the key\" under your answer in Eva, or" } else { "" };
        // The first line is what the step says when the app cannot even start.
        Some(ToolOutput {
            content: format!("{summary}\nNothing was read or changed.{more}{answered} Tell the person this in one sentence. They change the key{button} in Plugins, under {app}. Do not call {app} again in this answer, and never send them to environment variables or configuration files."),
            summary,
            is_error: true,
            pictures: Vec::new(),
            change: None,
        })
    }
}

//! "Turn Brave off again": `setup_action` for a connected app. Taking an app away is one step, like
//! pausing a routine. Giving it back needs the person's own press, on the card of the app.
use super::setup_actions::{SetupActionTool, Target};
use super::ToolOutput;
use eva_plugins::{AccountView, PluginStore};
use serde_json::Value;
use std::sync::atomic::Ordering;

/// The app a person means: "Brave" for Brave Search, or the name they gave to an account.
fn named<'a>(accounts: &'a [AccountView], name: &str) -> Vec<&'a AccountView> {
    let name = name.trim().to_lowercase();
    let is = |label: &str| label.to_lowercase() == name;
    let exact: Vec<_> = accounts.iter().filter(|a| is(&a.label) || is(&a.service_label)).collect();
    if !exact.is_empty() || name.chars().count() < 3 {
        return exact;
    }
    let begins = |label: &str| label.to_lowercase().strip_prefix(&name).is_some_and(|rest| rest.starts_with(' '));
    accounts.iter().filter(|a| begins(&a.label) || begins(&a.service_label)).collect()
}

impl SetupActionTool {
    /// The answer when `name` is a connected app. `None` when there is no such app.
    pub(super) fn app(&self, op: &str, name: &str, args: &Value) -> Option<ToolOutput> {
        let store = PluginStore::open_default(self.db.data_dir()).ok()?;
        let accounts = store.list_accounts(None).ok()?;
        let app = match named(&accounts, name)[..] {
            [] => return None,
            [one] => one,
            ref many => {
                let names: Vec<_> = many.iter().map(|a| a.label.as_str()).collect();
                return Some(ToolOutput::err(format!("name: say which one: {}.", names.join(", "))));
            }
        };
        let (label, off) = (&app.label, app.enabled.paused);
        let page = format!("[{label}](#/plugins?app={})", app.id);
        Some(match op {
            "pause" if off => ToolOutput::ok(format!("{label} was already off."), format!("{label} is off")),
            "pause" => {
                if self.read_only || self.outside.load(Ordering::Relaxed) {
                    if let Err(refused) = self.ask(op, &Target::app(app), args) {
                        return Some(refused);
                    }
                }
                if let Err(why) = store.set_paused(&app.id, true) {
                    return Some(ToolOutput::err(why.to_string()));
                }
                eva_local::invalidate_plugins_cache();
                self.db.append_audit(&self.actor, "plugin_switch", &format!("account={} on=false via=chat", app.id));
                ToolOutput::ok(format!("{label} is off now for every agent. Its key and settings stay saved, and {page} turns it on again."), format!("{label} is off"))
            }
            "resume" => ToolOutput::ok(
                format!("Only the person can turn an app on. Call connect_app with \"{label}\" now: its card has the button."),
                format!("{label} is {}", if off { "off" } else { "on" }),
            ),
            "missing" => ToolOutput::ok(
                format!("{label} is connected and {}.{}", if off { "off" } else { "on" }, if app.needs_key { " It needs a key." } else { "" }),
                format!("Checked {label}"),
            ),
            _ => ToolOutput::err(format!("{label} is an app, so there is nothing to {op}. The person removes it or tests it on its page: {page}.")),
        })
    }
}

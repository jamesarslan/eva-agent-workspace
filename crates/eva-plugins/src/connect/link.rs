//! Connects a server a person agreed to: save it without giving it to anybody, ask it for its
//! tools, and only then let agents use it.

use std::collections::BTreeSet;
use std::time::Duration;

use eva_mcp::{ContentBlock, McpClient, McpError, McpToolDef, TransportConfig, Why};

use super::{about_the_key, sign_in, No, Understood};
use crate::access::{Access, App};
use crate::catalog::{AuthKind, FieldSpec, KeyCheck, ServerTemplate};
use crate::my_chrome;
use crate::own_services::is_own_service;
use crate::store::{AccountRecord, AccountView, OnlyFor, PluginStore};
use crate::vault::{get_secret, put_secret, Vault};
use crate::{Error, ErrorKind, Harness, ProgramLookup};

/// A first start may have to download the server.
const FIRST_START: Duration = Duration::from_secs(120);

/// Why a server did not answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// It wants a sign-in or another key. Holds what the server said about it.
    SignIn(String),
    /// Its program said no to the key and ended. Holds the sentence for a person.
    RefusedKey(String),
    /// The sign-in in the browser no longer works.
    Ended,
    /// Anything else, in words for a person.
    Other(String),
}

impl Trouble {
    /// One sentence for a person, for a server that has a key and one that has none.
    pub fn text(&self, has_key: bool) -> String {
        match self {
            Self::SignIn(_) if has_key => "The server did not accept the key. Copy it again from the page of the app, and check that it is allowed to be used with MCP.".into(),
            Self::SignIn(_) => "This server wants to know who you are.".into(),
            Self::Ended => "Your sign-in has ended. Sign in again.".into(),
            Self::RefusedKey(text) | Self::Other(text) => text.clone(),
        }
    }

    /// Whether another key or a new sign-in can help.
    pub fn refused_key(&self, has_key: bool) -> bool {
        *self == Self::Ended || has_key && matches!(self, Self::SignIn(_) | Self::RefusedKey(_))
    }
}

impl Understood {
    /// Plugins with sign-ins, browsers or parts to install keep their own form.
    pub fn needs_own_form(&self) -> bool {
        let entry = &self.entry;
        self.known
            && (entry.auth == AuthKind::ServerLogin
                || matches!(entry.id.as_str(), "blender" | "my-chrome")
                || matches!(&entry.server, Some(ServerTemplate::Stdio { command, .. }) if command == "eva" || command == "python"))
    }

    /// Ask for a key where the text named none and the server refused to answer without one.
    pub fn ask_for_key(&mut self) {
        self.send_with(sign_in::private_field("access_key", "Key", "A key or token from the settings page of this app."));
    }

    /// Use a sign-in in the browser instead of a key.
    pub fn use_sign_in(&mut self) {
        if let Some(entry) = self.entry.signed_in() {
            self.entry = entry;
            self.given.clear();
        } else {
            self.send_with(sign_in::field());
        }
    }

    /// The address at which a sign-in may be offered: the one the catalogue names, or a hosted
    /// server without a key.
    pub fn open_address(&self) -> Option<&str> {
        match &self.entry.server {
            _ if self.known => self.entry.sign_in.as_deref(),
            Some(ServerTemplate::Http { url, headers }) if !url.contains('{') && !headers.contains_key("Authorization") => Some(url),
            _ => None,
        }
    }

    /// The address to offer before anything else: an app of the catalogue takes a sign-in there,
    /// and the text named no key.
    pub fn sign_in_first(&self) -> Option<&str> {
        self.open_address().filter(|_| self.known && self.given.is_empty())
    }

    fn send_with(&mut self, field: FieldSpec) {
        let Some(ServerTemplate::Http { headers, .. }) = &mut self.entry.server else { return };
        if self.known || headers.contains_key("Authorization") {
            return;
        }
        headers.extend([sign_in::header(&field.slot)]);
        self.entry.auth = AuthKind::Token;
        self.entry.fields.push(field);
    }
}

/// Only a clear no counts. Any other answer, such as a limit, says nothing about the key.
fn refuses_key(client: &McpClient, check: KeyCheck) -> bool {
    let said = match client.call_tool(&check.tool, check.args, Some(Duration::from_secs(15)), None) {
        Ok(result) if result.is_error => result.content.iter().filter_map(|block| match block {
            ContentBlock::Text(text) => Some(text.as_str()),
            _ => None,
        }).collect::<Vec<_>>().join("\n"),
        Ok(_) => return false,
        Err(error) => error.to_string(),
    };
    about_the_key(&said) == Some(No::Key)
}

fn plain_words(error: McpError, transport: &TransportConfig, app: &str) -> Trouble {
    let local = matches!(transport, TransportConfig::Stdio { .. });
    Trouble::Other(match error {
        McpError::SignInNeeded { challenge, .. } => return Trouble::SignIn(challenge),
        McpError::Ended(ended) if ended.why == Why::RefusedKey => return Trouble::RefusedKey(ended.text(app)),
        McpError::Ended(ended) => ended.text(app),
        McpError::Timeout { .. } if local => "It started, but did not answer in time. The first start downloads it, so a second try is often faster.".into(),
        McpError::Timeout { .. } => "The server did not answer in time. Check the address, then try again.".into(),
        error => {
            let text = error.to_string();
            let code = text.split_once("HTTP ").map(|(_, rest)| rest.chars().take(3).collect::<String>());
            match code.as_deref() {
                Some("403") => "The server refused the connection (403). Check that your account may use it.".into(),
                Some("404" | "405" | "406") => "There is no MCP server at this address. Check it on the page of the app. It often ends with /mcp.".into(),
                Some(code) if code.starts_with('5') => format!("The server has a problem of its own ({code}). Try again later."),
                _ => {
                    let short: String = text.trim_start_matches("plugin transport error: ").chars().take(400).collect();
                    format!("{} did not connect. {short}", if local { "The program" } else { "The server" })
                }
            }
        }
    })
}

/// Keep dedicated readers and personal browser permissions on their own path.
pub fn offers_full_access(service: &str) -> bool {
    !matches!(service, "github-cli" | "notion-cli" | "slack" | "imap" | my_chrome::SERVICE)
        && !service.ends_with("-read")
}

impl<V: Vault> PluginStore<V> {
    /// Save a server and one account for it that no agent may use yet.
    ///
    /// `fields` and `secrets` are what the person typed. They win over what stood in the text.
    pub fn save_understood(
        &mut self,
        server: &Understood,
        label: &str,
        fields: &std::collections::BTreeMap<String, String>,
        secrets: &std::collections::BTreeMap<String, String>,
    ) -> Result<AccountView, Error> {
        let mut entry = server.entry.clone();
        let label = if label.trim().is_empty() { entry.label.clone() } else { label.trim().to_string() };
        if !server.known {
            entry.label = crate::catalog::clean_text(&label, 50);
            entry = self.add_own_service(entry)?;
        }
        let mut keys = server.given.clone();
        keys.extend(secrets.iter().filter(|(_, v)| !v.trim().is_empty()).map(|(k, v)| (k.clone(), v.trim().to_string())));
        let taken: BTreeSet<String> = self.account_records()?.iter().filter(|a| a.service == entry.id).map(|a| a.label.to_lowercase()).collect();
        let name = std::iter::once(label.clone()).chain((2..).map(|n| format!("{label} {n}")))
            .find(|n| !taken.contains(&n.to_lowercase())).unwrap_or(label);
        let saved = self.save_unassigned_account(&entry.id, &name, fields, &keys);
        if saved.is_err() && !server.known {
            self.forget_unused_service(&entry.id)?;
        }
        saved
    }

    /// Start or contact the server once and read its tools. Calls none of them, except the one small
    /// read that the catalogue names for an app that would not notice a wrong key otherwise.
    pub fn check_connection(&self, account_id: &str, programs: &dyn ProgramLookup) -> Result<Vec<McpToolDef>, Trouble> {
        let other = |e: Error| Trouble::Other(e.to_string());
        let account = self.account(account_id).map_err(other)?;
        let by_browser = account.signed_in;
        let mut config = self.attended_mcp_config(account_id, programs).map_err(|e| match e.kind() {
            ErrorKind::MissingKey if by_browser => Trouble::Ended,
            _ => other(e),
        })?;
        config.timeouts.initialize = if matches!(config.transport, TransportConfig::Stdio { .. }) { FIRST_START } else { Duration::from_secs(20) };
        config.timeouts.list_tools = Duration::from_secs(20);
        config.timeouts.shutdown = Duration::from_secs(3);
        let check = self.catalog().get(&account.service).and_then(|e| e.key_check.clone()).filter(|_| account.has.values().any(|has| *has));
        let mut refused = false;
        let listed = McpClient::connect(&config).and_then(|client| {
            let tools = client.list_tools();
            refused = tools.is_ok() && check.is_some_and(|check| refuses_key(&client, check));
            let _ = client.shutdown();
            tools
        });
        if refused {
            self.record_tested(account_id, false, 0).map_err(other)?;
            return Err(Trouble::RefusedKey(format!("{} refused this key. Copy it again, or paste another one.", account.service_label)));
        }
        let count = listed.as_ref().map_or(0, Vec::len) as u64;
        self.record_tested(account_id, listed.is_ok(), count).map_err(other)?;
        let tools = listed.map_err(|e| match plain_words(e, &config.transport, &account.service_label) {
            Trouble::SignIn(_) if by_browser => Trouble::Ended,
            trouble => trouble,
        })?;
        self.saw_tools(account_id, &tools).map_err(other)?;
        let names: Vec<String> = tools.iter().map(|t| t.name.clone()).collect();
        self.describe_own_service(account_id, &names).map_err(other)?;
        Ok(tools)
    }

    /// What a server gets for a saved private field. For a sign-in that is only the present
    /// token, renewed when it is about to end. Everything that reads a field to send it comes here.
    pub(crate) fn to_send(&self, record: &AccountRecord, slot: &str, saved: String) -> Result<String, Error> {
        if slot == "grant" && matches!(record.service.as_str(), "gmail-read" | "outlook-read") {
            return self.inbox_token(record, saved);
        }
        if slot != sign_in::SLOT {
            return Ok(saved);
        }
        match sign_in::SignIn::read(&saved) {
            None => return Ok(saved),
            Some(now) if now.fresh() => return Ok(now.access),
            Some(_) => {}
        }
        // A service may accept each renewal only once. Another Eva program can be first.
        let _lock = self.lock(".sign-in.lock")?;
        let saved = get_secret(self.vault(), &record.id, sign_in::SLOT)?.unwrap_or_default();
        let now = sign_in::SignIn::read(&saved).ok_or_else(|| Error::missing_key("Sign in again in Plugins, or with `eva mcp add`."))?;
        if now.fresh() {
            return Ok(now.access);
        }
        let new = now.renewed()?;
        put_secret(self.vault(), &record.id, sign_in::SLOT, &new.text())?;
        Ok(new.access)
    }

    /// Put a new sign-in in the place of one that ended. Choices about agents and tools stay.
    pub fn sign_in_again(&self, account_id: &str, sign_in: &str) -> Result<(), Error> {
        let account = self.account(account_id)?;
        if !account.signed_in {
            return Err(Error::validation("This app does not use a sign-in in the browser."));
        }
        let _lock = self.lock(".sign-in.lock")?;
        put_secret(self.vault(), &account.id, sign_in::SLOT, sign_in)
    }

    /// Let these agents, or this chat, use a connected account.
    pub fn share_connection(&self, account_id: &str, only_for: Option<OnlyFor>) -> Result<(), Error> {
        let account = self.account(account_id)?;
        let mut harnesses: BTreeSet<Harness> = account.harnesses.iter().filter(|(_, on)| **on).filter_map(|(id, _)| Harness::parse(id).ok()).collect();
        if account.enabled.freehand_chat_only {
            harnesses.insert(Harness::Freehand);
        }
        self.set_account_engines(account_id, true, &harnesses)?;
        self.set_only_for(account_id, only_for)
    }

    /// Open a new connection for all of Eva's agents. An app of the catalogue reads alone and asks
    /// before changes. A server that the person added, or a private memory, asks about everything.
    /// The person's own Chrome stays closed until they share it.
    pub fn open_connection(&self, account_id: &str) -> Result<App, Error> {
        self.open_new_connection(account_id, false)
    }

    /// The caller has just created this account and shown the owner the access choice.
    /// The browser, provider scopes, tool changes and caller limits still have their own checks.
    pub fn open_new_connection(&self, account_id: &str, full: bool) -> Result<App, Error> {
        use crate::access::Rule;
        let account = self.account(account_id)?;
        if account.service == my_chrome::SERVICE {
            return self.app(account_id);
        }
        if full && offers_full_access(&account.service) {
            if account.enabled.eva != Some(false) || account.enabled.only_for.is_some()
                || account.enabled.paused || account.enabled.harnesses.values().any(|&on| on) {
                return Err(Error::validation("Use Manage access for a saved app."));
            }
            self.start_access(account_id, Access {
                reads: Rule::Allow, changes: Rule::Allow, danger: Rule::Allow, ..Access::default()
            })?;
        } else if !is_own_service(&account.service) && account.service != "neptune-memory" {
            self.start_access(account_id, Access::reading())?;
        }
        self.share_connection(account_id, None)?;
        self.app(account_id)
    }

    /// The accounts that already reach this same server.
    pub fn connected_to(&self, server: &Understood) -> Result<Vec<AccountView>, Error> {
        Ok(self.list_accounts(None)?.into_iter().filter(|account| {
            account.service == server.entry.id && server.known
                || is_own_service(&account.service)
                    && self.catalog().get(&account.service).is_some_and(|entry| entry.server == server.entry.server)
        }).collect())
    }
}

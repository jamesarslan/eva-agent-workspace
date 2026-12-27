//! A read-only view of the peer's model menu. Never a URL, key, path or launch argument.
use super::{id_ok, plain, ticket_ok, MAX_LINE, MAX_NAME, MAX_OPTIONS};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    /// Opaque row key. The peer rechecks the account, model and level before every use.
    pub key: String,
    #[serde(default)]
    pub effort: String,
    /// The last message reviewed when sharing an existing conversation with this choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed: Option<u64>,
}

impl Choice {
    pub(super) fn ok(&self, chat: bool) -> bool {
        ticket_ok(&self.key) && (self.effort.is_empty() || id_ok(&self.effort))
            && (chat || self.reviewed.is_none())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Menu {
    pub accounts: Vec<Account>,
    pub current: Option<Choice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub engine_label: String,
    pub local: bool,
    pub models: Vec<Model>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub model: String,
    pub efforts: Vec<String>,
    pub effort: String,
    pub default_effort: String,
    pub own_effort: bool,
    /// Empty for a model that can only chat.
    pub harness: String,
    /// Also available in the vendor's own Work program, when installed.
    pub own_harness: String,
    pub nitro: bool,
    pub favourite: bool,
    pub context: Option<u64>,
    pub free: bool,
    pub images: Option<bool>,
    pub video: Option<bool>,
    pub tools: Option<bool>,
}

impl Menu {
    pub fn ok(&self) -> bool {
        let mut ids = HashSet::new();
        self.accounts.len() <= MAX_OPTIONS && self.accounts.iter().all(|a| {
            ticket_ok(&a.id) && ids.insert(&a.id) && !a.models.is_empty()
                && !a.name.is_empty() && plain(&a.name, MAX_NAME) && plain(&a.kind, MAX_NAME)
                && plain(&a.engine_label, MAX_NAME) && a.models.iter().all(|m| {
                    ticket_ok(&m.id) && ids.insert(&m.id) && !m.name.is_empty()
                        && plain(&m.name, MAX_LINE) && plain(&m.model, MAX_LINE)
                        && (m.harness.is_empty() || id_ok(&m.harness)) && m.efforts.len() <= 16
                        && (m.own_harness.is_empty() || id_ok(&m.own_harness))
                        && m.efforts.iter().all(|level| id_ok(level))
                        && (m.effort.is_empty() || m.efforts.contains(&m.effort))
                        && (m.default_effort.is_empty() || id_ok(&m.default_effort))
                })
        }) && self.current.as_ref().is_none_or(|c| c.ok(false) && self.accounts.iter().flat_map(|a| &a.models)
            .any(|m| m.id == c.key && (c.effort.is_empty() || m.efforts.contains(&c.effort))))
    }
}

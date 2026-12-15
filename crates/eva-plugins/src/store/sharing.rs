//! Compare all three saved permissions before changing any of them.
use super::{
    is_valid_tool_name, now_utc, valid_pi_chat_names, AccountRecord, Error, PluginStore, Vault,
    INVALID_PI_NAMES,
};
use serde::Deserialize;
use std::collections::BTreeSet;

const STALE: &str = "This account changed. Refresh Plugins and review the tools again.";

/// Full, independent selections. Missing lists must never mean “clear” or “inherit”.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolSharing {
    pub allowed_tools: Vec<String>,
    pub omp_chat_tools: Vec<String>,
    pub pi_chat_tools: Vec<String>,
}

impl ToolSharing {
    fn normalize(&mut self) -> Result<(), Error> {
        for names in [
            &mut self.allowed_tools,
            &mut self.omp_chat_tools,
            &mut self.pi_chat_tools,
        ] {
            names.sort_unstable();
            if names.iter().any(|name| !is_valid_tool_name(name))
                || names.windows(2).any(|p| p[0] == p[1])
            {
                return Err(Error::validation(
                    "Choose each tool once using its exact name.",
                ));
            }
        }
        Ok(())
    }

    fn matches(&self, account: &AccountRecord) -> bool {
        self.allowed_tools == account.allowed_tools
            && self.omp_chat_tools == account.enabled.omp_chat_tools
            && self.pi_chat_tools == account.enabled.pi_chat_tools
    }

    fn additions<'a>(&'a self, old: &Self) -> Result<BTreeSet<&'a str>, Error> {
        if self
            .omp_chat_tools
            .iter()
            .chain(&self.pi_chat_tools)
            .any(|name| self.allowed_tools.binary_search(name).is_err())
        {
            return Err(Error::validation(
                "Approve each tool on the account before sharing it with Chat.",
            ));
        }
        if !valid_pi_chat_names(&self.pi_chat_tools) {
            return Err(Error::validation(INVALID_PI_NAMES));
        }
        let mut added = BTreeSet::new();
        for (next, previous) in [
            (&self.allowed_tools, &old.allowed_tools),
            (&self.omp_chat_tools, &old.omp_chat_tools),
            (&self.pi_chat_tools, &old.pi_chat_tools),
        ] {
            for name in next {
                if previous.binary_search(name).is_err() {
                    if name.contains(['*', '?', '[', ']']) {
                        return Err(Error::validation(
                            "Choose exact tool names without wildcards.",
                        ));
                    }
                    added.insert(name.as_str());
                }
            }
        }
        Ok(added)
    }
}

impl<V: Vault> PluginStore<V> {
    /// Resolve additions from a fresh server listing outside the write lock.
    /// Existing hidden names can stay or be revoked, never silently gain a scope.
    pub fn set_tool_sharing(
        &self,
        id: &str,
        mut expected: ToolSharing,
        mut next: ToolSharing,
        discover: impl FnOnce() -> Option<Vec<String>>,
    ) -> Result<(), Error> {
        expected.normalize()?;
        next.normalize()?;
        let original = self
            .load_store()?
            .accounts
            .remove(id)
            .ok_or_else(Error::no_account)?;
        if !expected.matches(&original) {
            return Err(Error::conflict(STALE));
        }
        let added = next.additions(&expected)?;
        if !added.is_empty() {
            let tools = discover().ok_or_else(|| {
                Error::conflict(
                    "Eva could not verify the new tools. Check the connection and try again.",
                )
            })?;
            let mut found = BTreeSet::new();
            for name in &tools {
                if added.contains(name.as_str()) && !found.insert(name.as_str()) {
                    return Err(Error::conflict(
                        "The plugin listed a new tool more than once. Check its tools again.",
                    ));
                }
            }
            if found != added {
                return Err(Error::conflict(
                    "The available tools changed. Check the list again.",
                ));
            }
        }
        let (_guard, mut store) = self.load_for_update()?;
        let record = store
            .accounts
            .get_mut(id)
            .ok_or_else(|| Error::conflict(STALE))?;
        if *record != original {
            return Err(Error::conflict(STALE));
        }
        if expected == next {
            return Ok(());
        }
        record.allowed_tools = next.allowed_tools;
        record.enabled.omp_chat_tools = next.omp_chat_tools;
        record.enabled.pi_chat_tools = next.pi_chat_tools;
        record.updated = now_utc();
        self.write_store_atomic(&store)
    }
}

//! Native Chat approvals belong to one account, independent of its position
//! in a filtered catalogue. Keep account labels out of the model's messages.
use super::{one_line, session_allow_for_plugin_tool, EvaDb};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
pub(super) struct PluginConsent {
    pub scope: String,
    label: String,
    allowed: Vec<String>,
}

impl PluginConsent {
    pub fn account(account: &eva_plugins::AccountRecord) -> Self {
        Self {
            scope: format!(
                "account:{}:{}",
                account.id,
                account.native_revision.as_deref().unwrap_or("original")
            ),
            label: account.label.clone(),
            allowed: account.allowed_tools.clone(),
        }
    }

    pub fn custom(server: &eva_mcp::CustomMcpServer) -> Self {
        // A custom server can be edited in place or replaced under the same ID.
        // Never put its URL, command or arguments in the approval key.
        let fingerprint = Sha256::digest(serde_json::json!(server).to_string().as_bytes());
        Self {
            scope: format!("custom:{fingerprint:x}"),
            label: String::new(),
            allowed: Vec::new(),
        }
    }

    pub fn display_name(&self, db: &EvaDb, service: &str) -> String {
        if self.label.is_empty() {
            return service.to_string();
        }
        format!(
            "{} · {}",
            service,
            one_line(&db.secrets_vault.scrub_output(&self.label))
        )
    }

    pub fn allow(&self, owner_label: &str, name: &str, title: &str) -> Option<(String, String)> {
        session_allow_for_plugin_tool(&self.scope, owner_label, name, title)
    }
}

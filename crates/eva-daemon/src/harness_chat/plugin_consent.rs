//! Native Chat approvals belong to one account, independent of its position
//! in a filtered catalogue. Keep account labels out of the model's messages.
use super::one_line;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
pub(super) struct PluginConsent {
    pub scope: String,
    label: String,
    /// Only the bundled catalogue entry, never a custom server with the same name.
    pub playwright: bool,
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
            playwright: account.service == "playwright",
        }
    }

    pub fn custom(server: &eva_mcp::CustomMcpServer) -> Self {
        // A custom server can be edited in place or replaced under the same ID.
        // Never put its URL, command or arguments in the approval key.
        let fingerprint = Sha256::digest(serde_json::json!(server).to_string().as_bytes());
        Self {
            scope: format!("custom:{fingerprint:x}"),
            label: String::new(),
            playwright: false,
        }
    }

    /// The app as the person knows it: with the name of the account when that says more.
    pub fn name(&self, service: &str) -> String {
        let label = one_line(&self.label);
        if label.is_empty() || label.eq_ignore_ascii_case(service) {
            service.to_string()
        } else {
            format!("{service} · {label}")
        }
    }
}

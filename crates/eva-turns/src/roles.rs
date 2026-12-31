//! Tool sets by role, read-only lane enforcement, and plain-language turn notices.

use eva_harness::{default_tools, Tool, ToolKind};
use serde::{Deserialize, Serialize};

/// Notice kind attached when a read-only backup lane answers a turn.
pub const NOTICE_KIND_BACKUP_MODEL: &str = "backup_model";

/// What an agent is allowed to do during a harness turn.
///
/// This restricts which tools are offered to the model at all, in addition to the
/// [`eva_harness::ApprovalGate`] which governs runtime confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolRole {
    /// A single supplied reference. Only the web reader and enabled
    /// reading instructions. No local files or action tools.
    Reference,
    /// A public briefing. The caller supplies keyless search and public page reads.
    PublicSearch,
    /// A briefing restricted to reads through selected accounts.
    AppBriefing,
    /// Only read-only tools (reading files, listing, searching, reading skills).
    ReadOnly,
    /// Read-only tools plus writing and editing files inside the workspace.
    WorkspaceWrite,
    /// All tools, including running commands.
    FullAccess,
}

impl ToolRole {
    /// Returns `true` if this role permits advertising a tool of `kind`.
    pub fn allows(self, kind: ToolKind) -> bool {
        match self {
            ToolRole::Reference | ToolRole::PublicSearch | ToolRole::AppBriefing | ToolRole::ReadOnly => matches!(kind, ToolKind::ReadOnly),
            ToolRole::WorkspaceWrite => matches!(kind, ToolKind::ReadOnly | ToolKind::FileWrite),
            ToolRole::FullAccess => true,
        }
    }
}

/// Effective role after applying a lane's `read_only` restriction.
///
/// A read-only lane cannot expand a web-only request into local file access.
pub fn effective_role(requested: ToolRole, lane_read_only: bool) -> ToolRole {
    if lane_read_only && matches!(requested, ToolRole::WorkspaceWrite | ToolRole::FullAccess) {
        ToolRole::ReadOnly
    } else {
        requested
    }
}

/// Filter an explicit list of tools to only those permitted by `role`.
pub fn filter_tools_for_role(tools: Vec<Box<dyn Tool>>, role: ToolRole) -> Vec<Box<dyn Tool>> {
    tools.into_iter().filter(|t| role.allows(t.kind()) && match role {
        ToolRole::Reference => matches!(t.name(), "read_page" | "read_skill"),
        ToolRole::AppBriefing => matches!(t.name(), "load_tools" | "use_plugin_tool"),
        ToolRole::PublicSearch => matches!(t.name(), "read_page" | "search_web"),
        _ => true,
    }).collect()
}

/// Build the default harness tool set filtered to `role`.
pub fn tools_for_role(role: ToolRole) -> Vec<Box<dyn Tool>> {
    filter_tools_for_role(default_tools(), role)
}

#[test]
fn read_only_lane_never_expands_a_reference() {
    for restricted in [false,true] {
        let role=effective_role(ToolRole::Reference,restricted);
        assert!(tools_for_role(role).is_empty());
    }
}

#[test]
fn public_search_never_inherits_local_tools() {
    for restricted in [false, true] {
        let role = effective_role(ToolRole::PublicSearch, restricted);
        assert_eq!(role, ToolRole::PublicSearch);
        assert!(tools_for_role(role).is_empty());
    }
}

/// A plain-language notice attached to a completed turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnNotice {
    pub kind: String,
    pub message: String,
}

/// Build the `backup_model` notice shown when a read-only lane answers a turn,
/// matching the daemon's plain-language wording.
pub fn backup_model_readonly_notice(label: &str) -> TurnNotice {
    let trimmed = label.trim();
    let model_ref = if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("Backup model on this computer")
    {
        "the backup model on this computer".to_string()
    } else {
        trimmed.to_string()
    };
    TurnNotice {
        kind: NOTICE_KIND_BACKUP_MODEL.to_string(),
        message: format!(
            "This answer came from {model_ref}. It can look things up but cannot start work or send anything, so those steps wait for you."
        ),
    }
}

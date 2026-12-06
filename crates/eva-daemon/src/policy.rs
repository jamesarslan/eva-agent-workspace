//! Rust-enforced Capability Policy for Specialist Dots.
//!
//! Security boundary is enforced in compiled code, NEVER by prompts alone:
//! - `ReadOnly` (Scout, Sentinel): cannot create drafts, mutate worktrees, or dispatch external actions.
//! - `DraftOnly` (Dispatch): can read mail/Slack and queue Approval Cards, NEVER send directly.
//! - `WorktreeWrite` (Forge): can launch/manage isolated `wb` runs; high-risk merges require Approval Card.
//! - `Orchestrator` (Eva): can delegate to specialists, edit Spaces, and consolidate digests; external writes require human approval.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityLevel {
    ReadOnly,
    DraftOnly,
    WorktreeWrite,
    Orchestrator,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    ReadEvents,
    WriteSpace,
    QueueApprovalDraft,
    LaunchWorkbenchRun,
    ExecuteApprovedAction,
    DirectExternalSend,
}

impl CapabilityLevel {
    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "draft_only" => Self::DraftOnly,
            "worktree_write" => Self::WorktreeWrite,
            "orchestrator" => Self::Orchestrator,
            _ => Self::ReadOnly,
        }
    }

    #[allow(dead_code)]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::DraftOnly => "draft_only",
            Self::WorktreeWrite => "worktree_write",
            Self::Orchestrator => "orchestrator",
        }
    }

    pub fn allows(&self, action: ActionKind) -> Result<(), String> {
        match (self, action) {
            (_, ActionKind::ReadEvents) => Ok(()),
            // No agent may EVER perform an unapproved direct external send (email/Slack/prod)
            (_, ActionKind::DirectExternalSend) => Err(
                "Sending messages directly is turned off. Save a draft for review so you can approve and send it yourself."
                    .into(),
            ),
            (Self::ReadOnly, _) => Err(
                "This assistant can only look up information and cannot make changes or start tasks."
                    .into(),
            ),
            (Self::DraftOnly, ActionKind::QueueApprovalDraft | ActionKind::WriteSpace) => Ok(()),
            (Self::DraftOnly, _) => Err(
                "This assistant can only save notes and prepare drafts for review. It cannot start coding tasks or run approved actions."
                    .into(),
            ),
            (Self::WorktreeWrite, ActionKind::LaunchWorkbenchRun | ActionKind::QueueApprovalDraft | ActionKind::WriteSpace) => Ok(()),
            (Self::WorktreeWrite, ActionKind::ExecuteApprovedAction) => Err(
                "Only you can run an approved action after confirming it.".into(),
            ),
            (Self::Orchestrator, ActionKind::WriteSpace | ActionKind::QueueApprovalDraft | ActionKind::LaunchWorkbenchRun) => Ok(()),
            (Self::Orchestrator, ActionKind::ExecuteApprovedAction) => Err(
                "Only you can run an approved action after confirming it.".into(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_read_only_and_blocks_direct_external_sends_for_all_dots() {
        assert!(CapabilityLevel::ReadOnly.allows(ActionKind::ReadEvents).is_ok());
        assert!(CapabilityLevel::ReadOnly.allows(ActionKind::LaunchWorkbenchRun).is_err());
        assert!(CapabilityLevel::ReadOnly.allows(ActionKind::QueueApprovalDraft).is_err());
        assert!(CapabilityLevel::DraftOnly.allows(ActionKind::QueueApprovalDraft).is_ok());
        assert!(CapabilityLevel::DraftOnly.allows(ActionKind::LaunchWorkbenchRun).is_err());
        assert!(CapabilityLevel::WorktreeWrite.allows(ActionKind::LaunchWorkbenchRun).is_ok());
        // Direct external send is ALWAYS blocked in code across all capability levels
        for cap in [
            CapabilityLevel::ReadOnly,
            CapabilityLevel::DraftOnly,
            CapabilityLevel::WorktreeWrite,
            CapabilityLevel::Orchestrator,
        ] {
            assert!(cap.allows(ActionKind::DirectExternalSend).is_err());
        }
    }
}

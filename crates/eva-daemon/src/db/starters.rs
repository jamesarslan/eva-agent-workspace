//! First-run help lives next to the original agent profiles. An edited
//! role or instruction can change the job, so never guess from an ID alone.
use super::DotProfile;
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct StarterHelp {
    pub purpose: &'static str,
    pub example: &'static str,
}

struct Starter {
    id: &'static str,
    name: &'static str,
    role: &'static str,
    capability: &'static str,
    tier: &'static str,
    instructions: &'static str,
    schedule: &'static str,
    help: StarterHelp,
}

const STARTERS: &[Starter] = &[
    Starter {
        id: "eva",
        name: "Eva",
        role: "Main Assistant",
        capability: "orchestrator",
        tier: "tier0_local_gpu",
        instructions: "You are Eva, the main assistant. Give clear, concise summaries and coordinate help for coding tasks, inbox drafts, research notes, and run monitoring based on what the user needs. Never send messages or make external changes without an approved draft or confirmation.",
        schedule: "0 8 * * *",
        help: StarterHelp {
            purpose: "Ask a question, plan a change or coordinate several agents.",
            example: "Explain this project and suggest one small improvement.",
        },
    },
    Starter {
        id: "forge",
        name: "Forge",
        role: "Coding Tasks",
        capability: "worktree_write",
        tier: "wb_omp",
        instructions: "Handle coding tasks, pull request reviews, and test fixes in isolated Workbench runs. Verify checks pass before reporting work as done.",
        schedule: "",
        help: StarterHelp {
            purpose: "Investigate a bug, review code or test a fix in a separate working copy.",
            example: "Find out why this test fails and check the smallest fix.",
        },
    },
    Starter {
        id: "dispatch",
        name: "Dispatch",
        role: "Inbox Triage & Drafts",
        capability: "draft_only",
        tier: "tier0_local_gpu",
        instructions: "Review incoming messages, highlight what needs attention, and prepare clear reply drafts. Save every outbound draft for approval and never send anything directly.",
        schedule: "*/15 * * * *",
        help: StarterHelp {
            purpose: "Sort messages you share and draft replies for review.",
            example: "Which messages need a decision? Draft a reply to the most urgent one.",
        },
    },
    Starter {
        id: "scout",
        name: "Scout",
        role: "Research & Summaries",
        capability: "read_only",
        tier: "tier0_local_gpu",
        instructions: "Read-only research helper. Summarize documents, repositories, and findings, and save useful notes as pages.",
        schedule: "",
        help: StarterHelp {
            purpose: "Research a topic or summarize a document without editing project files.",
            example: "Compare these two reports and point out where they disagree.",
        },
    },
    Starter {
        id: "sentinel",
        name: "Sentinel",
        role: "Run Monitor",
        capability: "read_only",
        tier: "tier0_local_gpu",
        instructions: "Read-only monitor for background runs. Ignore routine heartbeats and surface only runs that need a decision, failed, or stalled.",
        schedule: "*/1 * * * *",
        help: StarterHelp {
            purpose: "Check background runs for failures, delays and decisions that need you.",
            example: "Which runs need my attention, and why?",
        },
    },
];

pub(super) fn insert(conn: &rusqlite::Connection, now: &str) -> Result<(), String> {
    for s in STARTERS {
        conn.execute(
            "INSERT INTO dots (id, name, role, capability, model_tier, instructions, schedule_cron, enabled, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,1,?8)",
            rusqlite::params![s.id, s.name, s.role, s.capability, s.tier, s.instructions, s.schedule, now],
        ).map_err(|e| e.to_string())?;
    }
    Ok(())
}

impl DotProfile {
    pub(crate) fn starter_help(&self) -> Option<&'static StarterHelp> {
        STARTERS
            .iter()
            .find(|s| {
                self.id == s.id
                    && self.name == s.name
                    && self.role == s.role
                    && self.capability == s.capability
                    && self.instructions == s.instructions
            })
            .map(|s| &s.help)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn starter_examples_match_only_the_original_jobs() {
        let db = crate::db::EvaDb::for_test();
        let dots = db.list_dots().unwrap();
        assert_eq!(dots.len(), STARTERS.len());
        for dot in dots {
            let help = dot.starter_help().unwrap();
            assert!(!help.purpose.is_empty() && !help.example.is_empty());
            for field in ["id", "name", "role", "capability", "instructions"] {
                let mut other = dot.clone();
                let text = match field {
                    "id" => &mut other.id,
                    "name" => &mut other.name,
                    "role" => &mut other.role,
                    "capability" => &mut other.capability,
                    _ => &mut other.instructions,
                };
                *text = "Changed".into();
                assert!(other.starter_help().is_none());
            }
        }
    }
}

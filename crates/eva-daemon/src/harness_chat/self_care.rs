//! `check_eva`: Eva reads her own checks, models and settings so she can explain a problem with
//! herself, and proposes a repair that runs only after the person approves it on the usual card.
use super::{
    approval_step_key, one_line, optional_non_empty_str, push_notice, require_object, ApprovalOutcome,
    ApprovalPrompt, EvaConfig, EvaDb, MessageNotice, PluginApprovalMode, Tool, ToolContext, ToolKind,
    ToolOutput,
};
use crate::self_check;
use eva_doctor::{Outcome, Row, Status};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const NAME: &str = "check_eva";
const READ_ONLY_NOTE: &str =
    "Nothing was repaired, because the backup model is read-only. Use the Fix button under Settings, Health checks, or run eva doctor --fix.";

pub(super) struct CheckEvaTool {
    pub cfg: EvaConfig,
    pub db: EvaDb,
    pub actor: String,
    pub approval: PluginApprovalMode,
    pub notices: Arc<Mutex<Vec<MessageNotice>>>,
    pub lane_read_only: Arc<AtomicBool>,
}

impl Tool for CheckEvaTool {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        "Look at Eva's own condition: the checks of this computer (the same as eva doctor), whether each model answers, and the main settings without keys or passwords. Use it when the owner says something about Eva does not work, asks why a model does not answer, or asks how Eva is set up. Explain the first real problem in plain words and give its one next step. When a check says a repair is available you may call this again with repair set to that check's id: the owner sees what would change and decides. Eva has no repair for sign-ins, keys, model servers or other programs."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "repair": {
                    "type": "string",
                    "description": "Optional id of one check to repair (for example settings-file). Only for a check that says a repair is available. Leave it out to look at everything."
                }
            }
        })
    }

    // The look is read-only. A repair asks for approval itself, every time.
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        match args.get("repair").and_then(Value::as_str) {
            Some(id) => format!("Repairing {}", one_line(id)),
            None => "Checking how Eva is doing".to_string(),
        }
    }

    fn run(&self, args: Value, _ctx: &ToolContext<'_>) -> ToolOutput {
        let repair = require_object(&args, &["repair"]).and_then(|map| optional_non_empty_str(map, "repair"));
        match repair {
            Ok(None) => self.look(),
            Ok(Some(id)) => self.repair(&id, &args),
            Err(msg) => ToolOutput::err(msg),
        }
    }
}

impl CheckEvaTool {
    fn look(&self) -> ToolOutput {
        let report = match self_check::report_for_chat(&self.cfg, &self.db.data_dir()) {
            Ok(report) => report,
            Err(e) => return ToolOutput::err(format!("The checks could not run: {e}")),
        };
        let content = format!("{}\n\n{}", describe_rows(&report.rows), describe_settings(&self.cfg));
        let summary = match report.counts.fail + report.counts.warn {
            0 => "Checked Eva: nothing is wrong".to_string(),
            1 => "Checked Eva: 1 thing needs attention".to_string(),
            n => format!("Checked Eva: {n} things need attention"),
        };
        ToolOutput::ok(content, summary)
    }

    fn repair(&self, id: &str, args: &Value) -> ToolOutput {
        if self.lane_read_only.load(Ordering::Relaxed) {
            push_notice(&self.notices, MessageNotice::new("repair_not_run", READ_ONLY_NOTE));
            return ToolOutput::err(READ_ONLY_NOTE);
        }
        if id == eva_doctor::HIDDEN_BROWSER {
            return ToolOutput::err("Only the person can end that copy of their browser: in [Settings](#/settings) under Health checks, on the computer where Eva runs. Tell them so.");
        }
        let data_dir = self.db.data_dir();
        let Some(row) = self_check::check_row(&data_dir, id) else {
            return ToolOutput::err(format!("Eva has no repair named '{}'. Call check_eva without repair to see what is available.", one_line(id)));
        };
        let Some(plan) = row.repair.clone() else {
            let reason = self_check::repair(&self.cfg, &data_dir, id, None, true).map(|r| r.reason).unwrap_or_default();
            return ToolOutput::ok(
                format!("Nothing was changed. {}: {} {reason} {}", row.title, row.detail, row.fix),
                format!("No repair needed or available: {}", row.title),
            );
        };
        let shown = self_check::repair_fingerprint(&data_dir, &row);
        if let Err(refused) = self.ask(&row, &plan, &shown, args) {
            return refused;
        }
        let still_shown = self_check::check_row(&data_dir, id)
            .is_some_and(|now| self_check::repair_fingerprint(&data_dir, &now) == shown);
        if !still_shown {
            return ToolOutput::err("Nothing was changed, because the files changed while the question was open. Call check_eva again to see where things stand.");
        }
        let Some(result) = self_check::repair(&self.cfg, &data_dir, id, Some(plan), false) else {
            return ToolOutput::err("The check is gone, so nothing was changed.");
        };
        self.db.append_audit(&self.actor, "doctor_repair", &format!("check={} outcome={} via=chat", result.id, result.outcome));
        let mut content = format!("{}: {}. {}", result.title, result.outcome, result.reason);
        for change in &result.changes {
            content.push_str(&format!("\n- Done: {change}"));
        }
        for kept in &result.kept {
            content.push_str(&format!("\n- Kept copy: {kept}"));
        }
        if let Some(next) = result.after.as_ref().and_then(|row| row.repair.as_deref()) {
            content.push_str(&format!("\nAnother repair is available for this check and needs its own approval: {next}"));
        }
        if result.outcome == Outcome::Failed {
            return ToolOutput::err(content);
        }
        ToolOutput::ok(content, format!("Repaired: {}", result.title))
    }

    /// The normal approval card. An unattended routine cannot answer it, so it never repairs.
    fn ask(&self, row: &Row, plan: &str, fingerprint: &str, args: &Value) -> Result<(), ToolOutput> {
        let action = format!("repair {}", row.title.to_lowercase());
        let approval = match &self.approval {
            PluginApprovalMode::Interactive(approval) => approval,
            PluginApprovalMode::Unattended { refused } => {
                let sentence = format!("Refused to {action} because a repair needs approval and this routine runs unattended.");
                if let Ok(mut list) = refused.lock() {
                    list.push(sentence.clone());
                }
                push_notice(&self.notices, MessageNotice::new("repair_not_run", sentence.clone()));
                return Err(ToolOutput::err(sentence));
            }
        };
        let title = format!("Repair Eva: {}", row.title);
        let body = format!("{}\n\nWhat Eva will do: {plan}", row.detail);
        let answer = approval.ask(ApprovalPrompt {
            tool: NAME.to_string(),
            event_tool_name: NAME.to_string(),
            summary: one_line(&title),
            title,
            action_label: action.clone(),
            body: body.clone(),
            detail: body,
            fingerprint: format!("{NAME}:{fingerprint}"),
            step_key: approval_step_key(NAME, args),
            session_allow: None,
            facts: super::card::Facts::always("Eva asks before every repair."),
        });
        if answer == ApprovalOutcome::Allow {
            return Ok(());
        }
        let (why, summary) = super::card::not_run(&answer, &action);
        Err(ToolOutput {
            content: format!("Nothing was changed. Cannot {action}: {why}."),
            summary,
            is_error: true,
            pictures: Vec::new(),
            change: None,
        })
    }
}

fn describe_rows(rows: &[Row]) -> String {
    let (wrong, fine): (Vec<&Row>, Vec<&Row>) =
        rows.iter().partition(|r| matches!(r.status, Status::Warn | Status::Fail));
    let mut lines = vec![if wrong.is_empty() {
        "Nothing needs attention.".to_string()
    } else {
        "Needs attention:".to_string()
    }];
    for row in wrong {
        let word = if row.status == Status::Fail { "problem" } else { "warning" };
        let mut line = format!("- [{word}] {} (id {}): {}", row.title, row.id, row.detail);
        if !row.fix.is_empty() {
            line.push_str(&format!(" Next step: {}", row.fix));
        }
        if let Some(repair) = row.repair.as_ref().filter(|_| row.id != eva_doctor::HIDDEN_BROWSER) {
            line.push_str(&format!(" A repair is available: {repair}"));
        }
        lines.push(line);
    }
    let ready: Vec<&str> = fine.iter().filter(|r| r.status == Status::Ok).map(|r| r.title.as_str()).collect();
    if !ready.is_empty() {
        lines.push(format!("Fine: {}.", ready.join(", ")));
    }
    lines.join("\n")
}

/// The settings a person asks about, by name. Never the whole file: it can hold keys, addresses
/// of other people and private folders.
fn describe_settings(cfg: &EvaConfig) -> String {
    let on = |yes: bool| if yes { "on" } else { "off" };
    let file = cfg.settings_watch.report();
    let mut lines = vec!["Settings in use (keys and passwords are left out):".to_string()];
    if !file.message.is_empty() {
        lines.push(format!("- settings file: {}", file.message));
    }
    lines.push(format!("- version: {}", env!("CARGO_PKG_VERSION")));
    lines.push(format!("- address: {}", cfg.server.bind));
    lines.push(format!("- chat engine: {}, mode: {}", cfg.effective_chat_engine().as_str(), cfg.effective_chat_mode()));
    lines.push(format!("- waits for an approval: {} seconds", cfg.chat.approval_wait_secs));
    lines.push(format!("- older chat engine as a fallback: {}", on(cfg.chat.fallback_to_classic)));
    lines.push(format!("- Telegram: {}", on(cfg.telegram.enabled)));
    lines.push(format!("- web reading: {}", on(cfg.web.enabled)));
    lines.push(format!("- web terminal: {}", on(cfg.terminal.enabled)));
    lines.push(format!(
        "- morning brief: {}, own routines: {}",
        on(cfg.routines.morning_brief_enabled),
        on(cfg.routines.custom_enabled)
    ));
    let models: Vec<String> = self_check::model_names_for_chat(cfg)
        .iter()
        .map(|(_, name, enabled)| format!("{name} ({})", on(*enabled)))
        .collect();
    let models = if models.is_empty() { "none".to_string() } else { models.join(", ") };
    lines.push(format!("- models, in the order Eva asks them: {models}"));
    lines.join("\n")
}

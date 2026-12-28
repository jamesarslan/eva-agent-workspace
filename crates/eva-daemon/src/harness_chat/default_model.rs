//! `change_default_model`: which model answers new chats and which one takes over, asked for in a
//! chat. It changes the same settings as the Models page, and always asks the person first.
use super::{
    approval_step_key, one_line, push_notice, ApprovalContext, ApprovalOutcome, ApprovalPrompt, EvaConfig, EvaDb,
    MessageNotice, Tool, ToolContext, ToolKind, ToolOutput,
};
use crate::local::menu::wish;
use crate::stand_ins::{self, First};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub(crate) const NAME: &str = "change_default_model";
/// The line under the reply. With `data` the page asks there whether the next model may take over.
pub(super) const NOTICE: &str = "default_model";

pub(super) struct DefaultModel {
    pub cfg: EvaConfig,
    pub db: EvaDb,
    pub actor: String,
    pub approvals: ApprovalContext,
    pub notices: Arc<Mutex<Vec<MessageNotice>>>,
    pub lane_read_only: Arc<AtomicBool>,
    /// This chat has no model of its own, so it asks what Eva Native takes first.
    pub follows: bool,
}

impl DefaultModel {
    /// Whether the new default already counts for this chat, so that nobody offers to switch it too.
    fn here(&self) -> &'static str {
        if self.follows && stand_ins::first(&self.cfg, &self.db) == First::Order {
            "This chat follows the default, so its next message goes to that model already. Do not offer to switch this chat."
        } else {
            "This chat keeps the model in its message box."
        }
    }
}

impl Tool for DefaultModel {
    fn name(&self) -> &str {
        NAME
    }
    fn description(&self) -> &str {
        "Show or change which model answers new chats, and which one takes over when it does not answer. change: show (say what is set), default (new chats start with this model), take_over (this model is asked next when the default does not answer), leave_out (never use this model), only_default (no other model takes over). Use it when the person asks for one of these, for example \"make Gemini my default\". The person confirms each change on a card. For this chat alone use set_chat_model."
    }
    fn compact_description(&self) -> &str {
        "Show or change the default model for new chats and which model takes over when it does not answer."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{
            "change":{"type":"string","enum":["show","default","take_over","leave_out","only_default"]},
            "model":{"type":"string","description":"The model in the person's words, such as \"gemini\", or \"local model\" for the one on this computer."}},
            "required":["change"],"additionalProperties":false})
    }
    fn usage_hint(&self) -> Option<&str> {
        Some(r#"Example: {"change":"default","model":"gemini"}"#)
    }
    // It asks for approval itself before it changes something.
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn summarize(&self, args: &Value) -> String {
        let model = one_line(args["model"].as_str().unwrap_or_default().trim());
        match args["change"].as_str() {
            Some("default") => format!("Start new chats with {model}"),
            Some("take_over") => format!("Let {model} take over"),
            Some("leave_out") => format!("Stop using {model}"),
            Some("only_default") => "Let only the default model answer".into(),
            _ => "Look at the default model".into(),
        }
    }
    fn run(&self, args: Value, _: &ToolContext<'_>) -> ToolOutput {
        let change = args["change"].as_str().unwrap_or("show");
        if change == "show" {
            return match wish::standing(&self.cfg, &self.db) {
                Ok(now) => ToolOutput::ok(now.to_string(), "Looked at the default model"),
                Err(why) => ToolOutput::err(why),
            };
        }
        if self.lane_read_only.load(Ordering::Relaxed) {
            return ToolOutput::err("The backup model that answers now may only read. Tell the person to change this in [Models](#/models).");
        }
        let wish = match wish::plan(&self.cfg, &self.db, change, args["model"].as_str().unwrap_or_default().trim()) {
            Ok(wish) => wish,
            Err(why) => return ToolOutput::err(why),
        };
        let title = wish.title.clone();
        let answer = self.approvals.ask(ApprovalPrompt {
            tool: NAME.into(),
            event_tool_name: NAME.into(),
            summary: one_line(&title),
            title: title.clone(),
            action_label: "change the default model".into(),
            body: wish.body.clone(),
            detail: wish.body.clone(),
            fingerprint: format!("{NAME}:{change}:{title}"),
            step_key: approval_step_key(NAME, &args),
            session_allow: None,
            facts: super::card::Facts { yes: wish.yes.into(), ..super::card::Facts::always("Eva asks before she changes which model answers.") },
        });
        if answer != ApprovalOutcome::Allow {
            let (why, summary) = super::card::not_run(&answer, "change the default model");
            return ToolOutput { content: format!("Nothing was changed: {why}."), summary, is_error: true, pictures: Vec::new(), change: None };
        }
        match wish::carry_out(&self.cfg, &self.db, &self.actor, wish) {
            Ok(now) => {
                // The line stays in the chat. Whether another model may take over can change with one press
                // below it, so the page writes that part itself.
                let mut notice = MessageNotice::new(NOTICE, if now.asks { now.starts.clone() } else { now.to_string() });
                notice.data = now.asks.then(|| json!({ "asks": true, "account": now.chat.0, "model": now.chat.1 }));
                push_notice(&self.notices, notice);
                let mut told = format!("Done, the person agreed on the card. {now}");
                if now.asks {
                    told.push_str(" Under your reply the page asks whether the next model may take over. Do not ask that yourself.");
                }
                if change == "default" {
                    told = format!("{told} {}", self.here());
                }
                ToolOutput::ok(told, "Changed the default model")
            }
            Err(why) => ToolOutput::err(why),
        }
    }
}

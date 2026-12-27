//! Pages that check whether a person is here. Eva does not answer such a check and does not get
//! around it. It tells the model, and asks the person when the page itself is needed.
use super::{host, quoted, settle, ApprovalOutcome, ApprovalPrompt, ScreenTool, LOADING};
use crate::harness_chat::{Tool, ToolContext, ToolOutput};
use serde_json::{json, Value};

/// The name of the check that stands in the way of this page.
pub(super) fn check_on(state: &Value) -> Option<&str> {
    state["robot"].as_str().filter(|name| !name.is_empty())
}
/// The name of a check that is only a part of the page, for example below a form.
fn check_beside(state: &Value) -> Option<&str> {
    state["check"].as_str().filter(|name| !name.is_empty())
}

impl ScreenTool {
    /// What a model has to know about such a page, in one place.
    pub(super) fn only_a_person(&self, state: &Value) -> Option<String> {
        let name = check_on(state)?;
        let other = if self.web {
            "Find pages with search_web and open them here, or read them with read_page."
        } else {
            "Open another site."
        };
        let person = if self.read_only {
            ""
        } else {
            " When the person wants this very page, call op person now. Eva then shows them a card for it, so do not ask them yourself."
        };
        Some(format!(
            "This page checks whether a person is here ({}).\nEva does not answer such checks. Do not try it and do not open the page again. {other}{person}",
            quoted(name, 40).trim_matches('"')
        ))
    }

    /// The step was meant for the check itself.
    pub(super) fn is_the_check(&self, target: &Value) -> Option<String> {
        let name = quoted(check_beside(target)?, 40);
        Some(format!(
            "This is a check for a person ({}). Eva does not answer such checks. Use op person when it has to be answered, or go on without it.",
            name.trim_matches('"')
        ))
    }

    /// Ask the owner to answer the check. This card is never answered by a saved permission.
    pub(super) fn person(&self, ctx: &ToolContext<'_>) -> ToolOutput {
        let state = match self.act("pulse", 0, 0) {
            Ok(state) => state,
            Err(code) => return self.fail(code),
        };
        let Some(name) = check_on(&state).or_else(|| check_beside(&state)) else {
            return ToolOutput::err("This page does not check whether a person is here. Go on with it.");
        };
        let site = host(state["page"]["site"].as_str().unwrap_or(""));
        if !self.helped.lock().is_ok_and(|mut sites| sites.insert(site.clone())) {
            return ToolOutput::err(format!("The person was already asked about {site} in this answer. Go on without this page."));
        }
        let title = "This site wants to know that a person is here".to_owned();
        let detail = format!(
            "{site} shows a check ({}). Press Take over and answer it on the agent's screen, then press Continue.",
            quoted(name, 40).trim_matches('"')
        );
        let prompt = ApprovalPrompt {
            tool: self.name().into(),
            event_tool_name: self.name().into(),
            action_label: format!("Answer the check on {site}"),
            summary: format!("Waiting for a person on {site}"),
            body: detail.clone(),
            detail,
            title,
            fingerprint: format!("screen:{}", uuid::Uuid::new_v4()),
            step_key: format!("screen:person:{site}"),
            session_allow: None,
            facts: Default::default(),
        };
        let view = json!({"site":site,"robot":name});
        let answer = self.approvals.ask_about(prompt, None, Some((&self.control, view))).0;
        if !matches!(answer, ApprovalOutcome::Allow) {
            return ToolOutput::err(self.lost().unwrap_or_else(|| "The person did not answer the check. Go on without this page.".into()));
        }
        let now = match settle(&self.control, ctx.cancel, "", LOADING) {
            Ok(now) => now,
            Err(code) => return self.fail(code),
        };
        if check_on(&now).is_some() {
            return ToolOutput::err("The check is still there. Go on without this page.");
        }
        match self.look("observe") {
            Ok(view) => ToolOutput::ok(format!("The person answered the check. Go on with the page.\n{view}"), "A person answered the check"),
            Err(code) => self.fail(code),
        }
    }
}

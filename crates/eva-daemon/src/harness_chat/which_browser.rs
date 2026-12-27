//! "Can you see what is on the browser?" There are two: the agent's own one beside the chat, and
//! the person's Chrome. Eva knows which one is open, so she picks it here and no model has to ask.
//! When none is, the answer gets one button that opens the agent's own one.
use super::my_chrome::{Missing, PICKED};
use super::screen::{ScreenTool, NEEDED};
use super::{ApprovalContext, PluginSession, Tool, ToolContext, ToolOutput};
use crate::connect_card;
use crate::db::{EvaDb, MessageNotice};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) const PROMPT: &str = "\nWhen the person asks about the browser or an open page, or says to use the browser, call look_at_browser first, before any project file and before any question. \"This page\" or \"my browser\" without an address means that too. When they want to see how you search or open a page, call it with watch true and do that work in your own browser with agent_screen, not out of their sight with search_web or read_page.\n";

/// For the message that the button sends, when the browser is there.
pub(super) const GO_ON: &str = "\nThe person just pressed the button under your last answer. Your own browser is open beside this chat, they look at it, and you control it with agent_screen. Go on there with what they asked for before that, and ask nothing about the browser.\n";

/// Whether this message comes from the button under the last answer.
pub(super) fn pressed(db: &EvaDb, dot: &str, thread: &str, message: &str) -> bool {
    let last = || db.prompt_history(dot, thread, 4).ok()?.into_iter().rev().find(|m| m.sender == "assistant");
    message.trim() == "Go on." && last().is_some_and(|m| m.notices.iter().any(|n| n.kind == NEEDED))
}

/// The agent's own browser, as this chat finds it.
pub(super) enum Own {
    /// The chat has control of it and can look.
    Given(Box<ScreenTool>),
    /// The person looks at it beside this chat and has not given control.
    Open,
    Closed,
    /// This agent has none.
    None,
}

pub(super) struct LookAtBrowser {
    pub own: Own,
    /// The apps of this chat, when the person's Chrome is one of them, and its name there.
    pub chrome: Option<(Arc<PluginSession>, String)>,
    pub missing: Option<Missing>,
    pub approvals: ApprovalContext,
    /// The person named Chrome, so the agent's own browser is not the one.
    pub names_chrome: bool,
}

pub(super) fn names_chrome(question: &str) -> bool {
    let question = question.to_lowercase();
    ["chrome", "crome", "chorme"].iter().any(|word| question.contains(word))
}

/// The number of the tab that Chrome's list marks, or of the first one.
fn tab(list: &str) -> Option<u64> {
    let tabs = || list.lines().skip_while(|line| *line != "## Pages").skip(1)
        .map_while(|line| Some((line.split_once(": ")?.0.parse().ok()?, line)));
    tabs().find(|(_, line)| line.ends_with("[selected]")).or_else(|| tabs().next()).map(|(id, _)| id)
}

impl LookAtBrowser {
    fn in_chrome(&self, session: &PluginSession, key: &str, ctx: &ToolContext<'_>) -> ToolOutput {
        // Both answers fit into one result, and the page gets the most of it.
        let within = |output_limit| ToolContext { output_limit, ..*ctx };
        let list = session.call_plugin_tool(key, "list_pages", json!({}), &within(ctx.output_limit / 4));
        let Some(id) = tab(&list.content).filter(|_| !list.is_error) else {
            return list;
        };
        let page = session.call_plugin_tool(key, "take_snapshot", json!({"pageId":id}), &within(ctx.output_limit / 3 * 2));
        if page.is_error {
            return page;
        }
        ToolOutput::ok(format!("{}\n{PICKED}\n{}", list.content, page.content), "Looked at your Chrome")
    }

    /// Nothing can be seen. The model says so in one sentence, and the card under it is the button.
    fn needs(&self, why: &str, card: Option<MessageNotice>, then: &str) -> ToolOutput {
        let step = if card.is_some() { "The button for it is under your answer" } else { then };
        let mut out = ToolOutput::err(format!("You cannot see a browser now: {why}. Tell the person that in one sentence. {step}. So ask no question, and do not look for a browser in files. Finding or reading public pages needs no browser."));
        out.summary = "No browser to look at yet".into();
        self.show(card);
        out
    }

    fn show(&self, card: Option<MessageNotice>) {
        if let Ok(mut notices) = self.approvals.notices.lock() {
            notices.retain(|old| card.as_ref().is_none_or(|new| old.kind != new.kind));
            notices.extend(card);
        }
    }

    /// One button opens the agent's own browser. The person's Chrome is the other choice on the card.
    fn own(&self, now: &str, watch: bool) -> ToolOutput {
        let chrome = self.missing.as_ref().filter(|_| self.chrome.is_none()).map(|missing| match missing {
            Missing::Unconnected => json!({ "connect": "My Chrome" }),
            Missing::Unshared(account) => json!({ "account": account }),
            Missing::Forbidden => json!({ "agent": self.approvals.dot_id }),
            Missing::SwitchedOff => Value::Null,
        });
        let data = json!({ "agent": self.approvals.dot_id, "first": true, "now": now, "chrome": chrome });
        let card = MessageNotice::card(NEEDED, "", data);
        if !watch {
            let why = if now == "open" { "your own browser is open beside this chat, but you have no control of it" } else { "your own browser is not open" };
            return self.needs(why, Some(card), "");
        }
        self.show(Some(card));
        let mut out = ToolOutput::err("Your own browser is not open for this chat yet. The button that opens it is under your answer, and you go on there as soon as the person presses it. Say only that, in one sentence. Do not search or read pages now: they want to see it.");
        out.summary = "Waits for the browser".into();
        out
    }
}

impl Tool for LookAtBrowser {
    fn name(&self) -> &str {
        "look_at_browser"
    }
    fn description(&self) -> &str {
        "Read what the browser shows right now, or get your own browser for this chat. Call it first when the person asks what is open, shown or searched in the browser or on the screen, says \"this page\" or \"my browser\", wants the browser used, or wants to see you open a page or search, also in few or misspelled words. Eva picks the browser that is meant."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{"watch":{"type":"boolean","description":"True when the person wants to see how you search or open pages, for example \"open wikipedia and show me\""}}})
    }
    fn kind(&self) -> eva_harness::ToolKind {
        eva_harness::ToolKind::ReadOnly
    }
    fn summarize(&self, _: &Value) -> String {
        "Looking at the browser".into()
    }
    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let watch = args["watch"] == true;
        match (&self.own, &self.chrome) {
            (Own::Given(screen), _) if !self.names_chrome => match screen.gone() {
                None => screen.run(json!({"op":"observe"}), ctx),
                Some((why, now)) => {
                    // The answer says why, so the card is only its button.
                    let card = MessageNotice::card(NEEDED, "", json!({ "agent": self.approvals.dot_id, "now": now }));
                    self.needs(why.trim_end_matches('.'), Some(card), "")
                }
            },
            (Own::Open, _) if !self.names_chrome => self.own("open", watch),
            // The person's own Chrome is open in front of them already. To watch, they look at the agent's.
            (_, Some((session, key))) if self.names_chrome || !watch => self.in_chrome(session, key, ctx),
            (Own::Closed | Own::None, _) if !self.names_chrome => self.own("closed", watch),
            _ => {
                let missing = self.missing.clone().unwrap_or(Missing::Unconnected);
                let chrome = |data| Some(MessageNotice::card("chrome_needed", "", data));
                let card = match &missing {
                    Missing::Unconnected => Some(MessageNotice { connect: Some("My Chrome".into()), ..MessageNotice::new(connect_card::NOTICE, "") }),
                    Missing::Unshared(account) => chrome(json!({ "account": account })),
                    Missing::Forbidden => chrome(json!({ "agent": self.approvals.dot_id })),
                    Missing::SwitchedOff => None,
                };
                self.needs(&format!("the person's Chrome could show it, but {}", missing.state()), card, &format!("Tell them to {}", missing.step()))
            }
        }
    }
}

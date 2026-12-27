//! `eva agents`: whom you can talk to in the running Eva.

use crate::chat::api::{text, ChatApi};
use crate::chat::talk::{agents, find_agent, named, Agent, Models};
use crate::chat::{self, daemon, since_text, ChatArgs};
use crate::{emit_error, out_line, print_json, Style};
use clap::Subcommand;
use serde_json::{json, Value};
use std::io;
use std::process::ExitCode;

#[derive(Subcommand)]
pub(crate) enum AgentsAction {
    /// List the agents you can talk to.
    List,

    /// Show what one agent does, its instructions, model and newest chats.
    Show {
        /// Agent name or ID.
        name: String,
    },

    /// Chat with one agent. The same as `eva chat --agent NAME`.
    Chat {
        /// Agent name or ID.
        name: String,
    },
}

pub(crate) fn run_agents(action: Option<AgentsAction>, json: bool, style: &Style) -> io::Result<ExitCode> {
    if let Some(AgentsAction::Chat { name }) = &action {
        return chat::run(&ChatArgs::of(&["--agent", name]), json, style);
    }
    let shown = daemon::connect().map_err(|e| e.user_message()).and_then(|api| match &action {
        Some(AgentsAction::Show { name }) => show(api.as_ref(), name, json),
        _ => list(api.as_ref(), json, style),
    });
    match shown {
        Ok(Shown::Json(value)) => print_json(&value),
        Ok(Shown::Rows(rows)) => {
            for row in rows {
                out_line(&row)?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(why) => emit_error(&why, json, 1),
    }
}

enum Shown {
    Json(Value),
    Rows(Vec<String>),
}

fn facts(a: &Agent) -> Value {
    json!({ "id": a.id, "name": a.name, "role": a.role, "enabled": a.enabled })
}

fn list(api: &dyn ChatApi, json: bool, style: &Style) -> Result<Shown, String> {
    let all = agents(api).map_err(|e| e.message)?;
    if json {
        return Ok(Shown::Json(json!({ "agents": all.iter().map(facts).collect::<Vec<_>>() })));
    }
    let widest = all.iter().map(|a| eva_tui::width(&a.name)).max().unwrap_or(0);
    let mut rows: Vec<String> = all
        .iter()
        .map(|a| {
            let off = if a.enabled { "" } else { "  (turned off)" };
            format!("{}  {}{}", eva_tui::pad(&a.name, widest), eva_tui::clean(&a.role), style.dim(off))
        })
        .collect();
    rows.push(style.dim("Use eva agents show NAME for details and eva agents chat NAME to start a chat."));
    Ok(Shown::Rows(rows))
}

fn show(api: &dyn ChatApi, name: &str, json: bool) -> Result<Shown, String> {
    let words = |e: crate::chat::api::Refusal| e.message;
    let all = agents(api).map_err(words)?;
    // An agent that is turned off can be looked at too.
    let agent = match named(&all, name.trim()) {
        Some(agent) => agent,
        None => find_agent(&all, name)?,
    };
    let saved = api.get("/api/agents").map_err(words)?;
    let starter = &saved["starters"][&agent.id];
    let dot = saved["dots"].as_array().into_iter().flatten().find(|d| text(d, "id") == agent.id).cloned().unwrap_or_default();
    let models = Models::load(api).map_err(words)?;
    let model = agent.route().map(|route| models.label(route));
    let chats = crate::chat::talk::recent(api, std::slice::from_ref(agent), 5).map_err(words)?;
    if json {
        let mut value = facts(agent);
        if starter.is_object() {
            value["starter"] = starter.clone();
        }
        value["instructions"] = json!(text(&dot, "instructions"));
        value["model"] = json!(model);
        value["chats"] = chats.iter().map(|c| json!({ "id": c.id, "title": c.title, "updated_at": c.updated })).collect();
        return Ok(Shown::Json(value));
    }
    let mut rows = vec![
        format!("{} · {}{}", eva_tui::clean(&agent.name), eva_tui::clean(&agent.role), if agent.enabled { "" } else { " · turned off" }),
        format!("Model: {}", model.as_deref().unwrap_or("Eva's order (eva lanes shows it)")),
        String::new(),
        eva_tui::clean(text(&dot, "instructions")),
    ];
    if let (Some(purpose), Some(example)) = (starter["purpose"].as_str(), starter["example"].as_str()) {
        rows.insert(3, format!("{}\nTry “{}”\n", eva_tui::clean(purpose), eva_tui::clean(example)));
    }
    if !chats.is_empty() {
        rows.extend([String::new(), "Newest chats:".into()]);
        rows.extend(chats.iter().map(|c| format!("  {}  {} · {}", c.id, eva_tui::clean(&c.title), since_text(&c.updated))));
    }
    if agent.enabled {
        rows.extend([String::new(), format!("Talk to it: eva agents chat {}", agent.id)]);
    }
    Ok(Shown::Rows(rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::fake::FakeEva;

    fn rows(shown: Shown) -> String {
        match shown {
            Shown::Rows(rows) => rows.join("\n"),
            Shown::Json(value) => value.to_string(),
        }
    }

    #[test]
    fn agents_are_listed_with_eva_first_and_shown_without_control_characters() {
        let eva = FakeEva::new(false);
        let all = rows(list(&eva, false, &Style::plain()).unwrap());
        assert!(all.starts_with("Eva       Main Assistant\nScout     Research\n"), "{all}");
        assert!(all.contains("Sentinel  Monitor  (turned off)"), "{all}");
        let Shown::Json(json) = list(&eva, true, &Style::plain()).unwrap() else { panic!() };
        assert_eq!(json["agents"][0], json!({ "id": "eva", "name": "Eva", "role": "Main Assistant", "enabled": true }));

        let one = rows(show(&eva, "scout", false).unwrap());
        assert!(one.contains("Read and summarize.") && !one.contains('\u{1b}'), "{one}");
        assert!(one.contains("eva agents chat scout"), "{one}");
        assert!(one.contains("Summarize a report.") && one.contains("Compare the two drafts."));
        let detail = rows(show(&eva, "Scout", true).unwrap());
        assert!(detail.contains("\"example\":\"Compare the two drafts.\""));
        // Looking at an agent that is turned off is fine, talking to it is not offered.
        let off = rows(show(&eva, "Sentinel", false).unwrap());
        assert!(off.contains("turned off") && !off.contains("eva agents chat"), "{off}");
        assert!(show(&eva, "nobody", false).is_err());
    }
}

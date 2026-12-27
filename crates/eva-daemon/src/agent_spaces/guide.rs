//! What Eva tells a model about its own app, and the tool that changes the model of a chat.

use std::sync::{Arc, Mutex};

use eva_harness::{Tool, ToolContext, ToolKind, ToolOutput};
use serde_json::{json, Value};

use crate::config::EvaConfig;
use crate::db::{EvaDb, MessageNotice};

/// Local models read this too, so it stays short. A test checks every address in it.
pub(crate) const INSTRUCTION: &str = "\n\n<eva_app>\n\
The person reads this in the Eva app. When they ask where something is or how to do it, use only this list and link the page, like [Plugins](#/plugins). Do not make up pages, menus or buttons.\n\
On the left, on a phone under Chats, are all chats and coding sessions, on top what needs them. Search there finds words in them, pages and settings.\n\
- [Chat](#/): conversations with you and with other agents\n\
- [Tools](#/connections): web search on or off, browser, voice, their apps and MCP servers\n\
- [Settings](#/settings), and from there:\n\
- [Models](#/models): local and cloud models, accounts and the order they answer in\n\
- [Computers](#/machines), [This computer](#/computer), [Usage](#/usage), [Terminal](#/terminal), [First steps](#/first-steps)\n\
In the menu once used:\n\
- [Routines](#/routines): tasks that run on a schedule\n\
- [Agents](#/agents): make and edit agents, their instructions, permissions and skills\n\
- [Build](#/factories): larger builds, planned and checked\n\
By Search or your link:\n\
- [Today](#/today): decisions that wait for them, running work and checks\n\
- [Work](#/work): start a coding session in a project folder\n\
- [Skills](#/market), [Packs](#/packs): find and add them\n\
- [Watch](#/watch-factory): see agents at work\n\
- [Templates](#/templates): ready-made prompts\n\
- [Library](#/library): earlier answers by agent and folder\n\
- [Runs](#/runs), [Session history](#/sessions): earlier jobs\n\
- [Plugins](#/plugins): tools from other apps, and who may use them\n\
In Chat, the project, the mode and the model with its level are at the message box, plus adds files, pictures, videos, apps, skills and templates, and / lists commands. Messages have Copy, the last answer Regenerate, the last question Edit. The menu of an answer makes a skill of it. The menu of a chat renames, archives or deletes it.\n\
Bring a chat along, in Search, opens a chat they had in Claude Code, Codex, OMP, Pi or OpenCode here.\n\
In Models, Manage beside an account changes its key. Transfer setup there takes settings to another computer.\n\
In a terminal, eva service stop stops Eva and eva service status tells whether she starts at login.\n\
</eva_app>";

/// In place of the list in a small window. The list itself is then a skill.
pub(crate) const SHORT: &str = "\n\nThe person reads this in the Eva app. When they ask where something is in Eva or how to do it there, first read the skill eva-app, and link the page it names. Do not make up pages, menus or buttons.";

pub(crate) fn as_skill() -> eva_turns::SkillSource {
    let what = "Where things are in the Eva app and how to do them there: its pages with their links, the buttons of a chat, changing a key.";
    eva_turns::SkillSource::new("eva-app", what, |_| Ok(INSTRUCTION.trim().to_string())).only_in_small_windows()
}

const CHANGE_MODEL: &str = "\nWhen the person asks for another model in this chat, call set_chat_model. It counts from their next message.";

#[derive(Clone, Debug, PartialEq)]
struct Choice {
    selector: String,
    label: String,
}

/// The model this turn picked for the next messages of the chat, kept with the reply.
#[derive(Clone, Default)]
pub(crate) struct NextModel(Arc<Mutex<Option<Choice>>>);

impl NextModel {
    /// The tool and its words, when there is more than one model of Eva's own to choose from.
    /// For an agent that keeps to itself only the person chooses another model.
    pub(crate) fn offer(&self, cfg: &EvaConfig, db: &EvaDb) -> Option<(&'static str, Box<dyn Tool>)> {
        let choices: Vec<Choice> = crate::local::native_lanes_for_chat(cfg, db, None)
            .unwrap_or_default()
            .iter()
            .filter(|l| l.enabled && !matches!(l.kind, eva_router::LaneKind::Cli { .. }))
            .map(|l| Choice { selector: format!("lane:{}", l.id), label: l.display_label(&l.id).to_string() })
            .collect();
        if choices.len() < 2 || !super::may_ask_others(db.agent.as_ref()) {
            return None;
        }
        Some((CHANGE_MODEL, Box::new(SetChatModel { choices, next: self.clone() })))
    }

    /// The page reads the choice from the kind and shows the text under the reply.
    pub(crate) fn notice(&self) -> Option<MessageNotice> {
        let choice = self.0.lock().ok()?.clone()?;
        Some(MessageNotice::new(
            format!("chat_model:{}", choice.selector),
            format!("Your next messages in this chat go to {}.", choice.label),
        ))
    }
}

struct SetChatModel {
    choices: Vec<Choice>,
    next: NextModel,
}

impl SetChatModel {
    fn names(&self) -> Vec<&str> {
        self.choices.iter().map(|c| c.label.as_str()).collect()
    }
}

impl Tool for SetChatModel {
    fn name(&self) -> &str {
        "set_chat_model"
    }
    fn description(&self) -> &str {
        "Change which model answers the next messages in this chat. Use it only when the person asks for another model. This answer is still yours."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{"model":{"type":"string","enum":self.names()}},
            "required":["model"],"additionalProperties":false})
    }
    // It changes nothing on this computer, only what the composer of this chat has selected.
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn summarize(&self, args: &Value) -> String {
        match args["model"].as_str().filter(|m| self.names().contains(m)) {
            Some(model) => format!("Switch this chat to {model}"),
            None => "Switch the model of this chat".into(),
        }
    }
    fn run(&self, args: Value, _: &ToolContext<'_>) -> ToolOutput {
        let asked = args["model"].as_str().unwrap_or_default().trim();
        let same = |c: &&Choice| c.label.eq_ignore_ascii_case(asked) || c.selector.eq_ignore_ascii_case(asked);
        let Some(choice) = self.choices.iter().find(same) else {
            return ToolOutput::err(format!("Choose one of: {}. Others are added in Models.", self.names().join(", ")));
        };
        if let Ok(mut next) = self.next.0.lock() {
            *next = Some(choice.clone());
        }
        ToolOutput::ok(
            format!("{} answers from the person's next message in this chat.", choice.label),
            format!("Switched this chat to {}", choice.label),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pages the search box of the app opens: their names and addresses.
    fn pages() -> Vec<(String, String)> {
        let app = eva_web::asset("ui/app.js").map(|a| String::from_utf8_lossy(a.bytes).into_owned()).unwrap();
        let value = |line: &str, key: &str| line.split(&format!("{key}: \"")).nth(1)?.split('"').next().map(str::to_owned);
        app.lines()
            .filter(|l| l.contains("group: \"Page\""))
            .filter_map(|l| Some((value(l, "label")?, value(l, "href")?)))
            .collect()
    }

    #[test]
    fn the_guide_is_short_and_names_every_page_as_the_app_does() {
        let words = format!("{INSTRUCTION}{CHANGE_MODEL}").split_whitespace().count();
        assert!(words < 350, "{words} words");
        let mut named: Vec<(String, String)> = INSTRUCTION
            .split("](")
            .zip(INSTRUCTION.split("](").skip(1))
            .map(|(before, after)| (before.rsplit('[').next().unwrap().into(), after.split(')').next().unwrap().into()))
            .skip(1) // The example of a link.
            .collect();
        let mut real = pages();
        named.sort();
        real.sort();
        assert!(real.len() > 20);
        assert_eq!(named, real);
    }

    /// A model must not deny what the app can do, and must not name a button that is gone.
    #[test]
    fn the_guide_names_the_buttons_a_new_person_asks_for() {
        for (button, file) in [
            ("Bring a chat along", "ui/one-list.js"),
            ("Transfer setup", "ui/models-overview.js"),
            ("Manage", "ui/account-row.js"),
        ] {
            let page = eva_web::asset(file).map(|a| String::from_utf8_lossy(a.bytes).into_owned()).unwrap();
            assert!(page.contains(&format!("text: \"{button}\"")), "{file} has no {button}");
            assert!(INSTRUCTION.contains(button), "the guide does not name {button}");
        }
    }

    #[test]
    fn only_configured_models_can_be_chosen_and_the_reply_says_which() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let lane = |id: &str, on: bool| format!(
            "[[lanes]]\nid=\"{id}\"\nlabel=\"Model {id}\"\nkind=\"openai\"\nenabled={on}\nbase_url=\"http://127.0.0.1:9/v1\"\nmodel=\"{id}\"\n");
        let cfg: EvaConfig = toml::from_str(&[lane("one", true), lane("two", true), lane("off", false)].concat()).unwrap();
        let next = NextModel::default();
        let (words, tool) = next.offer(&cfg, &db).unwrap();
        assert!(words.contains("set_chat_model"));
        assert_eq!(tool.parameters_schema()["properties"]["model"]["enum"], json!(["Model one", "Model two"]));

        let ws = eva_harness::Workspace::new(dir.path()).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let ctx = ToolContext { output_limit: 0, ..ToolContext::new(&ws, &cancel) };
        assert!(tool.run(json!({"model":"Model off"}), &ctx).is_error);
        assert!(next.notice().is_none());
        assert!(!tool.run(json!({"model":"model TWO"}), &ctx).is_error);
        let notice = next.notice().unwrap();
        assert_eq!((notice.kind.as_str(), notice.text.as_str()),
            ("chat_model:lane:two", "Your next messages in this chat go to Model two."));

        let single: EvaConfig = toml::from_str(&lane("one", true)).unwrap();
        assert!(NextModel::default().offer(&single, &db).is_none());
    }
}

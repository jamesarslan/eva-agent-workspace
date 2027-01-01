//! "Add a video skill", in a chat or a Work session: the agent shows up to three skills from the
//! public hubs on a card under its reply. The search runs at once only when the person spoke of a
//! skill. Otherwise the card offers it, and nothing leaves this computer before the person agrees.
//! Adding one is a press on the card.
//!
//! What a hub writes about its skills can try to steer an agent, so the model gets their short names
//! and Eva's own check, and never their descriptions.

use std::sync::{Arc, Mutex};

use eva_harness::{Tool, ToolContext, ToolKind, ToolOutput};
use serde_json::{json, Value};

use crate::db::{EvaDb, MessageNotice};
use crate::market::find;

pub(crate) const NOTICE: &str = "find_skill";
const SHOWN: usize = 3;

pub(crate) struct FindSkill {
    pub(crate) db: EvaDb,
    pub(crate) notices: Arc<Mutex<Vec<MessageNotice>>>,
    /// The person's own messages, the newest first.
    pub(crate) said: Vec<String>,
    /// The project this chat or session belongs to: its id and name.
    pub(crate) project: Option<(String, String)>,
    /// Without the suggestion card of Chat, a skill the agent wrote comes on this one.
    pub(crate) can_write: bool,
}

/// Whether the person spoke of a skill in this message or the one before.
fn asked(said: &[String]) -> bool {
    const WORDS: &[&str] = &["skill", "fähigkeit", "beceri", "yetenek", "compétence", "habilidad", "competenza", "vaardigheid", "umiejętnoś", "навык", "スキル", "技能", "스킬"];
    said.iter().take(2).any(|text| {
        let low = text.to_lowercase();
        WORDS.iter().any(|w| low.contains(w))
    })
}

impl FindSkill {
    fn show(&self, text: String, data: Value) -> Result<(), String> {
        let mut data = data;
        if let Some((id, name)) = &self.project {
            data["project"] = json!({"id": id, "name": name});
        }
        let mut notices = self.notices.lock().map_err(|_| "Eva could not show the card. Try again.")?;
        // A second search answers the same wish.
        notices.retain(|n| n.kind != NOTICE);
        notices.push(MessageNotice::card(NOTICE, text, data));
        Ok(())
    }

    fn written(&self, draft: &Value) -> Result<String, String> {
        let part = |name: &str| draft[name].as_str().unwrap_or_default();
        let made = find::written(&self.db, part("name"), part("when"), part("steps"))?;
        self.show(format!("Eva wrote the skill {}. Read it, then add it.", made.name), json!({"query": made.name, "items": [made.shown]}))?;
        Ok("Your skill is on the card under your reply. Nothing is added yet. The person reads it and presses Add.".into())
    }

    fn search(&self, query: &str) -> Result<String, String> {
        let words = find::searchable(&self.db, query)?;
        if !asked(&self.said) {
            self.show(format!("Eva can look for a skill about {words} in the public hubs."), json!({"query": words}))?;
            return Ok(format!("The person did not ask for a skill, so nothing was searched. The card under your reply offers to search the public hubs for “{words}”. Say in one sentence why that would help."));
        }
        let (rows, problems) = find::search(&self.db, &words, SHOWN)?;
        let trouble = if problems.is_empty() { String::new() } else { format!(" Not everything could be asked: {}", problems.join(" ")) };
        let list: Vec<String> = rows.iter().map(|c| format!("- {}{}", c.name, if c.serious { ": Eva’s check refuses it" } else { "" })).collect();
        let found = rows.len();
        self.show(
            if found == 0 { format!("Eva found no skill about {words}.") } else { format!("Skills about {words} from the public hubs. Nothing is added yet.") },
            json!({"query": words, "items": rows.into_iter().map(|c| c.shown).collect::<Vec<_>>(), "problems": problems}),
        )?;
        if found == 0 {
            if self.db.hub_skills {
                return Ok(format!("No skill about {words} was found.{trouble} Offer to try different search words."));
            }
            let write = if self.can_write { "call find_skill with a draft" } else { "use suggest_learning" };
            return Ok(format!("No skill about {words} was found.{trouble} Offer to write one. If the person agrees, look first at what the task needs, then {write}."));
        }
        Ok(format!("The card under your reply shows:\n{}\nIt has what each one does, contains and was checked for. Nothing is added yet. The person reads them and presses Add. Say so in one or two sentences and do not repeat the list.{trouble}", list.join("\n")))
    }
}

impl Tool for FindSkill {
    fn name(&self) -> &str {
        NOTICE
    }
    fn description(&self) -> &str {
        "Look for a ready-made skill (instructions for one kind of task) when the person asks to add or find a skill. Shows a card with up to three from the public hubs, already checked. It adds nothing: the person presses Add."
    }
    fn parameters_schema(&self) -> Value {
        let mut fields = json!({"query":{"type":"string","description":"What the skill is about, in one to three plain English words, such as video or release notes. No names, paths or keys."}});
        if self.can_write {
            fields["draft"] = json!({"type":"object","description":"Only when nothing was found and the person wants you to write it: your own skill for the card.",
                "properties":{"name":{"type":"string","description":"Short, with dashes."},"when":{"type":"string","description":"When to use it, in one sentence."},"steps":{"type":"string","description":"The steps and how to check the result."}},
                "required":["name","when","steps"],"additionalProperties":false});
        }
        json!({"type":"object","properties":fields,"required":["query"],"additionalProperties":false})
    }
    // This only puts a card under the reply.
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn summarize(&self, args: &Value) -> String {
        if args["draft"].is_object() { "Show a skill Eva wrote".into() } else { "Look for a skill".into() }
    }
    fn run(&self, args: Value, _: &ToolContext<'_>) -> ToolOutput {
        let done = match &args["draft"] {
            draft if self.can_write && draft.is_object() => self.written(draft),
            _ => self.search(args["query"].as_str().unwrap_or_default()),
        };
        match done {
            Ok(said) => ToolOutput::ok(said, "Showed a card with skills"),
            Err(e) => ToolOutput::err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn tool(db: &EvaDb, said: &str, can_write: bool) -> FindSkill {
        FindSkill { db: db.clone(), notices: Arc::default(), said: vec![said.into()], project: Some(("p1".into(), "demo-repo".into())), can_write }
    }

    #[test]
    fn a_wish_nobody_spoke_only_offers_the_search_and_a_draft_can_be_added() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let workspace = eva_harness::Workspace::new(dir.path()).unwrap();
        let cancel = AtomicBool::new(false);
        let ctx = ToolContext::new(&workspace, &cancel);
        let unasked = tool(&db, "Cut the first ten seconds from intro.mp4", true);
        let done = unasked.run(json!({"query": "video editing"}), &ctx);
        assert!(!done.is_error && done.content.contains("nothing was searched"), "{}", done.content);
        let card = unasked.notices.lock().unwrap()[0].clone();
        assert_eq!((card.kind.as_str(), card.data.unwrap()), (NOTICE, json!({"query": "video editing", "project": {"id": "p1", "name": "demo-repo"}})));
        for private in ["report for jo@example.com", "/home/user/video", "a b c d e f g", "", "key 4915112345678"] {
            assert!(unasked.run(json!({"query": private}), &ctx).is_error, "{private}");
        }
        let draft = json!({"query": "video", "draft": {"name": "trim-video", "when": "Use to cut a clip.", "steps": "1. Ask for the start and the end.\n2. Check the length."}});
        assert!(unasked.run(draft.clone(), &ctx).content.contains("Your skill is on the card"));
        let cards = unasked.notices.lock().unwrap().clone();
        assert_eq!(cards.len(), 1, "one card for one wish");
        let row = &cards[0].data.as_ref().unwrap()["items"][0];
        assert_eq!((&row["name"], &row["source"], &row["serious"]), (&json!("trim-video"), &json!("Written by Eva"), &json!(false)));
        assert!(tool(&db, "", false).parameters_schema()["properties"]["draft"].is_null(), "Chat has its own card for that");
        for said in ["add a video skill", "Füge eine Fähigkeit für Videos hinzu", "video için bir beceri ekle"] {
            assert!(asked(&[said.into()]), "{said}");
        }
    }
}

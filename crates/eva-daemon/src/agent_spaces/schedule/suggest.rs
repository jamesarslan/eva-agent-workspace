//! Match only the labels the owner can see. Never inspect old chats, bot
//! instructions or saved prompts to decide who should see a new request.
use super::{may_use_internet, overview, routines, EvaDb, RoutineSchedule};
use serde_json::{json, Value};
use std::collections::BTreeSet;

fn topics(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.chars().count() > 2)
        .filter_map(|s| {
            let word = s.to_lowercase();
            match word.as_str() {
                "the" | "and" | "for" | "from" | "with" | "our" | "your" | "this" | "that"
                | "about" | "please" | "can" | "you" | "use" | "using" | "new" | "bot"
                | "agent" | "assistant" | "scheduled" | "schedule" | "task" | "create" | "run"
                | "send" | "check" | "prepare" | "give" | "report" | "reports" | "brief"
                | "briefing" | "summarize" | "summarise" | "summary" | "daily" | "every"
                | "each" | "day" | "morning" | "evening" | "night" | "week" | "weekly"
                | "weekday" | "weekdays" | "monday" | "tuesday" | "wednesday" | "thursday"
                | "friday" | "saturday" | "sunday" | "free" | "web" | "search" | "searches"
                | "monitor" | "watch" | "look" | "read" | "write" | "find" | "latest" | "top" => {
                    None
                }
                "headlines" | "headline" => Some("news".into()),
                "email" | "emails" | "inbox" => Some("mail".into()),
                _ => Some(word),
            }
        })
        .collect()
}

// The result is a hint, never permission to schedule. An equal match leaves
// the choice to the owner, independent of the order agents were created.
pub(crate) fn suggest(
    db: &EvaDb,
    text: &str,
    schedule: &RoutineSchedule,
    needs_web: bool,
) -> Option<Value> {
    let words = topics(text);
    let settings = overview(db).ok()?;
    let routines = routines::list_records(db).ok()?;
    let mut best = (false, 0, false);
    let mut choice = None;
    let tokens = |s: &str| {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
    };
    let request = tokens(text);
    for agent in db.list_dots().ok()? {
        let prefs = settings.get(&agent.id);
        if !agent.enabled
            || prefs.is_some_and(|p| p.archived)
            || (needs_web && !may_use_internet(prefs))
        {
            continue;
        }
        let count = |label: &str| topics(label).intersection(&words).count();
        let name = tokens(&agent.name);
        let named = !name.is_empty()
            && request
                .windows(name.len() + 1)
                .any(|w| matches!(w[0].as_str(), "ask" | "use" | "have") && w[1..] == name);
        let profile = count(&format!("{} {}", agent.name, agent.role));
        let similar = routines
            .iter()
            .filter(|r| r.agent == agent.id)
            .filter_map(|r| {
                let hits = count(&r.name);
                let same_time = r.schedule.kind == schedule.kind
                    && r.schedule.time == schedule.time
                    && r.schedule.on == schedule.on;
                (hits > 0).then_some(((hits, same_time, r.enabled), r))
            })
            .max_by_key(|(rank, _)| *rank);
        let (hits, same_time, _) = similar.map(|(rank, _)| rank).unwrap_or_default();
        let rank = (named, profile + hits, same_time);
        if rank > best {
            best = rank;
            let routine = similar.map(|(_, r)| {
                json!({
                    "id":r.id, "name":r.name, "enabled":r.enabled, "same_time":same_time
                })
            });
            choice = Some(json!({"id":agent.id,"named":named,"routine":routine}));
        } else if rank == best {
            choice = None;
        }
    }
    choice
}

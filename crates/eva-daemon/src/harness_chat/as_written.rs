//! What the person wrote about the model and its level in the message that is about to be answered.
use super::*;
use crate::local::menu::{asked, with_level};

/// The choice for this answer and the next ones, and the quiet lines that say so. `own` holds the
/// models of the agent when the message names none.
pub(super) fn follow(
    cfg: &EvaConfig,
    db: &EvaDb,
    chosen: Option<&str>,
    own: Option<&Result<Vec<Lane>, String>>,
    text: &str,
) -> (Option<String>, Vec<MessageNotice>) {
    let before = chosen.unwrap_or_default().trim();
    let first = |choice| crate::local::native_lanes_for_chat(cfg, db, choice).ok()?.into_iter().find(|lane| lane.enabled);
    if !crate::own_words::may_ask(text) {
        return (None, Vec::new());
    }
    let lane = match own {
        Some(own) => own.as_ref().ok().and_then(|lanes| lanes.first().cloned()),
        None => first(chosen),
    };
    let Some(lane) = lane else { return (None, Vec::new()) };
    let wish = asked::wish(cfg, db, &lane, &lane.limits.thinking_level, text);
    let (mut choice, mut notices) = (None, Vec::new());
    if let Some((level, text)) = wish.level {
        let next = with_level(without_level(cfg, before), level);
        notices.push(if level.is_empty() {
            MessageNotice::new("level_unknown", text)
        } else if db.model_routes.is_some() {
            // The page sends the saved choice of such an agent with every message.
            MessageNotice::new("level_as_written", format!("{text}, for this answer"))
        } else {
            // The page reads the choice for the next messages from the kind.
            MessageNotice { before: Some(before.into()), ..MessageNotice::new(format!("chat_model:{next}"), text) }
        });
        choice = (!level.is_empty()).then_some(next);
    }
    notices.extend(wish.other.map(|other| MessageNotice {
        switch_to: Some(other.clone()),
        ..MessageNotice::new("model_named", format!("You named {}. This chat uses {}.", other.name, wish.label))
    }));
    (choice, notices)
}

/// `lane:one:high` without its level, unless a model of the settings has this very name.
fn without_level<'a>(cfg: &EvaConfig, choice: &'a str) -> &'a str {
    let whole = choice.strip_prefix("lane:").is_some_and(|id| cfg.lanes.iter().any(|lane| lane.id == id));
    match choice.rsplit_once(':') {
        Some((model, level)) if !whole && (level == "default" || eva_router::EFFORT_LEVELS.contains(&level)) => {
            if model == "thinking" { "" } else { model }
        }
        _ => choice,
    }
}

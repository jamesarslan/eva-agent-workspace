//! What a person's own message asks of the model that answers it: the names that a sentence can hold
//! for `own_words`, and what follows for this model.
use super::called::model_name;
use super::named::{squeezed, Named};
use super::*;
use crate::{level_words, own_words, server_effort};
use eva_router::{effort_name, Lane, LaneKind};
use own_words::Names;

#[derive(Debug, Default)]
pub(crate) struct Wish {
    /// How the model that answers is called.
    pub(crate) label: String,
    /// The level to set and the line about it. The level is empty when nothing can be set.
    pub(crate) level: Option<(&'static str, String)>,
    /// Another connected model that the message names for the work.
    pub(crate) other: Option<Other>,
}

/// The row of the menu that one button switches to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Other {
    pub account: String,
    pub model: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
}

/// Read `text`, which `lane` is about to answer with the level `now`.
pub(crate) fn wish(cfg: &EvaConfig, db: &EvaDb, lane: &Lane, now: &str, text: &str) -> Wish {
    let model = match &lane.kind {
        LaneKind::OpenAi { model, .. }
        | LaneKind::Vertex { model, .. }
        | LaneKind::Codex { model, .. }
        | LaneKind::ChatGpt { model, .. } => model.as_str(),
        LaneKind::Cli { .. } => "",
    };
    let mut wish = Wish { label: model_name(db, lane), ..Default::default() };
    if !own_words::may_ask(text) {
        return wish;
    }
    let (names, rows) = names(cfg, db, &[&wish.label, model]);
    let asked = own_words::asked(text, &names);
    if let Some(wanted) = asked.level {
        // A person's own server says itself which levels it takes.
        server_effort::refresh(server_effort::place(lane).into_iter().collect());
        let level = level_words::taken(&crate::model_catalog::lane_thinking_levels(lane), wanted);
        wish.level = (level.is_empty() || level != now).then(|| (level, line(&wish.label, wanted, level)));
    }
    wish.other = asked.other.map(|(place, level)| {
        let row = &rows[place];
        let effort = level.map_or("", |level| level_words::taken(&row.levels, level));
        Other { account: row.account.clone(), model: row.model.clone(), name: row.name.clone(), effort: effort.into() }
    });
    wish
}

fn line(label: &str, wanted: &str, level: &str) -> String {
    let name = effort_name(wanted);
    match level {
        "" => format!("You asked for {name} thinking, but {label} has no levels to choose. Nothing was changed."),
        same if same == wanted => format!("Thinking: {name}, as you wrote"),
        other => format!("Thinking: {}, because {label} does not take {name}", effort_name(other)),
    }
}

/// "Google: Gemini 4 Neon (free)" is called "Gemini 4 Neon", `google/gemini-4-neon:free` is the same.
fn plain_name(name: &str) -> String {
    let name = name.split('(').next().unwrap_or_default();
    let name = name.rsplit_once(": ").map_or(name, |(_, name)| name);
    let name = name.rsplit_once('/').map_or(name, |(_, name)| name);
    squeezed(name.split(':').next().unwrap_or_default())
}

/// A name must be more than a common word, so that "fast" or "work" is never read as a model.
fn telling(name: &String) -> bool {
    name.len() >= 5 && name.chars().any(|c| c.is_ascii_digit()) && name.chars().any(char::is_alphabetic)
}

/// The name in the menu, the model ID, and the label from the settings.
fn names_of(row: &MenuModel) -> Vec<String> {
    let mut names = [&row.name, &row.model, &row.id, &row.detail].map(|name| plain_name(name)).to_vec();
    names.retain(telling);
    names.sort();
    names.dedup();
    names
}

/// The last word of a name, which people use alone when they talk to that model: "neon xhigh".
fn short(name: &str) -> Option<String> {
    let word = name.split(|c: char| !c.is_alphanumeric()).rfind(|w| w.chars().all(char::is_alphabetic) && w.len() >= 4)?;
    Some(word.to_lowercase())
}

/// What people call a model without its version: "muse glimmer" for `muse-glimmer-1.5-30b`. One word
/// alone, such as "gemini", can be anything.
fn family(name: &str) -> Option<String> {
    let name = name.rsplit('/').next().unwrap_or(name).split(':').next().unwrap_or_default();
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let end = words.iter().position(|word| word.starts_with(|c: char| c.is_ascii_digit()))?;
    (end >= 2).then(|| squeezed(&words[..end].join(" ")))
}

/// `own` is the name of the model that answers here. The rows are the other connected models.
fn names(cfg: &EvaConfig, db: &EvaDb, own: &[&str]) -> (Names, Vec<Named>) {
    let accounts = Facts::read(cfg, db, omp_caps(false)).map(|facts| facts.accounts()).unwrap_or_default();
    sort_out(&accounts, own)
}

fn sort_out(accounts: &[Account], own: &[&str]) -> (Names, Vec<Named>) {
    let mut names = Names { own: own.iter().map(|name| plain_name(name)).filter(telling).collect(), ..Default::default() };
    names.own.extend(own.iter().filter_map(|name| short(name)));
    let mut rows = Vec::new();
    // A model that is switched on in the menu comes before the same one in a long list.
    for on in [true, false] {
        for account in accounts.iter().filter(|account| account.state == "ready") {
            for row in account.models.iter().filter(|row| row.on == on && !row.id.is_empty() && named::native(account, row)) {
                let all = names_of(row);
                if all.is_empty() || all.iter().any(|name| names.own.contains(name) || names.others.iter().any(|(other, _)| other == name)) {
                    continue;
                }
                names.others.extend(all.into_iter().map(|name| (name, rows.len())));
                rows.push(named::named(account, row));
            }
        }
    }
    // It counts only when one connected model alone is called so.
    let called: Vec<Option<String>> = rows.iter().map(|row| family(&row.name)).collect();
    let ours: Vec<String> = own.iter().filter_map(|name| family(name)).collect();
    for (at, name) in called.iter().enumerate().filter_map(|(at, name)| Some((at, name.as_ref()?))) {
        if !ours.contains(name) && called.iter().flatten().filter(|other| *other == name).count() == 1 {
            names.others.push((name.clone(), at));
        }
    }
    (names, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_model_under_two_accounts_is_one_name() {
        let row = |id: &str, name: &str, on| MenuModel { id: id.into(), model: id.into(), name: name.into(), on, ..Default::default() };
        let account = |id: &str, engine, state, models| Account { id: id.into(), engine, state, models, ..Default::default() };
        let accounts = [
            account("omp", "omp", "ready", vec![row("gpt-7", "GPT-7", true)]),
            account("router", "harness", "ready", vec![
                row("google/gemini-4-neon:free", "Google: Gemini 4 Neon (free)", true),
                row("openai/gpt-6.3-astra", "OpenAI: GPT-6.3 Astra", false),
                row("auto", "Auto", true),
            ]),
            account("chatgpt", "harness", "ready", vec![row("gpt-6.3-astra", "GPT-6.3 Astra", true)]),
            account("gone", "harness", "sign_in", vec![row("qwen4-max", "Qwen4 Max", true)]),
        ];
        let (names, rows) = sort_out(&accounts, &["Gemini 4 Neon", "gemini-4-neon"]);
        assert_eq!(names.own, ["gemini4neon", "gemini4neon", "neon", "neon"]);
        assert_eq!(rows.iter().map(|row| (row.account.as_str(), row.name.as_str())).collect::<Vec<_>>(), [("chatgpt", "GPT-6.3 Astra")]);
        assert_eq!(names.others, [("gpt63astra".to_string(), 0)]);
        // Without its version only when it can be no other one.
        let local = |more: &[&str]| account("local", "harness", "ready", more.iter().map(|model| MenuModel { model: model.to_string(), ..row(&format!("lane-{model}"), "", true) }).collect());
        let others = |more: &[&str]| sort_out(&[local(more)], &["gemini-4-neon"]).0.others;
        assert!(others(&["muse-glimmer-1.5-30b", "gemini-4-argon"]).contains(&("museglimmer".to_string(), 0)));
        assert!(!others(&["muse-glimmer-1.5-30b", "muse-glimmer-2-8b", "gemini-4-argon"]).iter().any(|(name, _)| ["museglimmer", "gemini"].contains(&name.as_str())));
        assert_eq!(short("muse-glimmer-1.5-30b").as_deref(), Some("glimmer"));
        assert_eq!(short("GPT-6.3"), None);
        for (id, name) in [
            ("google/gemini-4-neon:free", "Gemini 4 Neon"), ("muse-glimmer-1.5-30b", "Muse Glimmer 1.5 30B"), ("gpt-6.3-astra", "GPT-6.3 Astra"),
            ("claude-opus-4-6", "Claude Opus 4.6"), ("My own model", "My own model"),
        ] {
            assert_eq!(super::super::called::readable(id), name);
        }
    }
}

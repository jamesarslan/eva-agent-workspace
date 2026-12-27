//! "with gemini 4 neon xhigh", "use extra high thinking", "think at max": the level or the model that
//! a person asks for.
use super::*;
use crate::level_words;

const HOW: [&str; 3] = ["thinking", "reasoning", "effort"];
const HOW_MUCH: [&str; 6] = ["thinking", "reasoning", "effort", "level", "mode", "set"];
/// What can stand between the name of a model and its level.
const JOINS: [&str; 11] = ["with", "at", "on", "in", "set", "to", "thinking", "reasoning", "effort", "level", "its"];
/// What can stand between "use" and what is used.
const FILL: [&str; 24] = [
    "the", "my", "a", "an", "it", "this", "that", "them", "only", "now", "please", "just", "model", "chat", "session", "to", "on", "at",
    "with", "in", "up", "over", "back", "your",
];
const DO: [&str; 17] = [
    "use", "using", "with", "via", "switch", "change", "run", "set", "put", "turn", "make", "raise", "lower", "think", "continue", "go", "start",
];
/// Small words that lead to a level: "at high thinking".
const PLACE: [&str; 4] = ["with", "at", "on", "in"];
/// After the wish the sentence ends or goes on with one of these. "high quality" is no level.
const GOES_ON: [&str; 19] = [
    "as", "for", "to", "and", "please", "now", "then", "here", "so", "but", "while", "from", "instead", "on", "in", "this", "thanks", "because",
    "since",
];
const NOT: [&str; 11] = ["not", "never", "no", "dont", "without", "avoid", "stop", "nor", "cannot", "cant", "wont"];
const ASKS: [&str; 11] = ["how", "what", "which", "why", "whether", "if", "when", "unless", "does", "did", "who"];
const TOLD: [&str; 28] = [
    "says", "said", "say", "told", "tells", "wrote", "writes", "recommends", "recommended", "suggests", "suggested", "advises", "according",
    "tried", "tested", "ran", "made", "built", "got", "saw", "heard", "generated", "yesterday", "previous", "feels", "seems", "last", "earlier",
];
const WEIGHS: [&str; 13] = [
    "compare", "comparing", "compared", "comparison", "vs", "versus", "than", "difference", "between", "benchmark", "benchmarks", "better",
    "worse",
];
const SOMEONE: [&str; 15] = [
    "i", "we", "they", "he", "she", "people", "users", "teams", "who", "most", "companies", "everyone", "someone", "models", "agents",
];
const WISHES: [&str; 8] = ["want", "need", "like", "prefer", "wish", "wanted", "let", "please"];
const BEING: [&str; 11] = ["am", "is", "are", "was", "were", "be", "been", "im", "youre", "of", "about"];
const OFTEN: [&str; 9] = ["always", "usually", "often", "normally", "mostly", "only", "also", "just", "sometimes"];
/// "for hard tasks" is advice for others and not about this message.
const ADVICE: [&str; 9] = ["tasks", "problems", "questions", "cases", "jobs", "workloads", "projects", "users", "prompts"];
/// "An agent that runs on Gemini 4 Neon high" and "an option to use high thinking" are the work itself.
const RUNS: [&str; 12] = [
    "agent", "agents", "bot", "routine", "routines", "team", "helper", "helpers", "subagent", "subagents", "reviewer", "settings",
];
const SHOWS: [&str; 6] = ["option", "button", "menu", "setting", "dropdown", "prompt"];
const LEADS_ON: [&str; 9] = ["to", "that", "which", "where", "should", "must", "let", "lets", "who"];
/// "Answer with low effort" is about the answer, "ideas with low effort" is not.
const THE_WORK: [&str; 21] = [
    "this", "it", "that", "answer", "reply", "respond", "go", "work", "run", "think", "continue", "please", "and", "again", "proceed", "start",
    "now", "just", "everything", "here", "all",
];

/// The names that count as a model, without spaces and signs.
#[derive(Debug, Default)]
pub(crate) struct Names {
    /// The model that this chat or session uses.
    pub(crate) own: Vec<String>,
    /// Every other one, with its place in the list of the caller.
    pub(crate) others: Vec<(String, usize)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Asked {
    /// The level for the model that answers here.
    pub(crate) level: Option<&'static str>,
    /// Another model that should do the work, and the level it was named with.
    pub(crate) other: Option<(usize, Option<&'static str>)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Whose {
    Unnamed,
    Own,
    Other(usize),
}

type Wish = (Whose, Option<&'static str>);

/// The level at `at` in words that mean nothing else there, and where they end.
fn level_at(words: &[String], at: usize) -> Option<(&'static str, usize)> {
    let two = is(words, at, &["extra", "very", "x"]) && is(words, at + 1, &["high"]);
    let one = is(words, at, &["low", "medium", "high", "xhigh", "max", "maximum", "highest", "lowest"]);
    let end = at + if two { 2 } else { 1 };
    (two || one).then(|| level_words::understood(&words[at..end].join(" "))).flatten().map(|level| (level, end))
}

fn skip(words: &[String], mut at: usize, any: &[&str], most: usize) -> usize {
    let end = at + most;
    while at < end && is(words, at, any) {
        at += 1;
    }
    at
}

/// The model named at `at` by its whole name. The longest name wins, because "Qwen4 Max" is one.
fn model_at(words: &[String], at: usize, names: &Names) -> Option<(Whose, usize)> {
    let mut text = String::new();
    let mut found = None;
    for (end, word) in words.iter().enumerate().skip(at).take(10) {
        if is_stop(word) || word == GONE {
            break;
        }
        text.push_str(word);
        if names.own.contains(&text) {
            found = Some((Whose::Own, end + 1));
        } else if let Some((_, place)) = names.others.iter().find(|(name, _)| *name == text) {
            found = Some((Whose::Other(*place), end + 1));
        }
    }
    found
}

fn ends(words: &[String], at: usize) -> bool {
    words.get(at).is_none_or(|word| is_stop(word)) || is(words, at, &GOES_ON)
}

/// Whether a wish without a verb stands alone. "Gemini 4 Neon high, GPT-6.3 Astra low" is a list.
fn alone(words: &[String], at: usize) -> bool {
    let listed = || (at..(at + 8).min(words.len())).any(|next| level_at(words, next).is_some());
    match words.get(at).map(String::as_str) {
        None | Some("." | ":" | "?" | "please" | "for" | "now" | "here") => true,
        Some(",") => !listed(),
        _ => false,
    }
}

/// "gemini 4 neon xhigh" and "gemini 4 neon with high thinking", or the name alone.
fn model_wish(words: &[String], at: usize, names: &Names, verb: Option<&str>) -> Option<(Wish, usize)> {
    let (whose, end) = model_at(words, at, names)?;
    let behind = skip(words, end, &JOINS, 3);
    if let Some((level, end)) = level_at(words, behind) {
        let end = skip(words, end, &HOW_MUCH, 2);
        let done = if verb.is_some() { ends(words, end) } else { alone(words, end) || is(words, end, &["as"]) };
        return done.then_some(((whose, Some(level)), end));
    }
    // Without a level only the plain order counts: "an app with GPT-6.3 Astra" may be the work itself.
    let as_what = is(words, end, &["as"]);
    let plain = match verb? {
        "use" | "switch" | "change" => ends(words, end),
        "with" | "using" | "run" => as_what,
        _ => false,
    };
    (plain && !is(words, end, &["in", "to", "so"])).then_some(((whose, None), end))
}

/// "extra high thinking", "thinking: high", "at max" after "think".
fn level_wish(words: &[String], at: usize, start: usize, verb: Option<&str>) -> Option<(Wish, usize)> {
    if let Some((level, end)) = level_at(words, at) {
        let how = skip(words, end, &HOW_MUCH, 3);
        let named = any_of(&words[end..how], &HOW);
        let only_level = words[at] == "xhigh" || words[at] == "x";
        let think = verb == Some("think") && at > start + 1;
        let fits = match verb {
            // At the start of a line: "extra high thinking please", or only "xhigh".
            None => (named || only_level) && alone(words, how),
            Some(_) => named || only_level || think,
        };
        let about_work = !verb.is_some_and(|verb| PLACE.contains(&verb))
            || only_level
            || any_of(&words[end..how], &["thinking", "reasoning"])
            || starts(words, start)
            || is(words, start - 1, &THE_WORK);
        return (fits && about_work && ends(words, how)).then_some(((Whose::Unnamed, Some(level)), how));
    }
    let how = skip(words, at, &HOW_MUCH, 3);
    if !any_of(&words[at..how], &HOW) {
        return None;
    }
    let behind = skip(words, how, &[":", "to", "at", "up"], 2);
    let (level, end) = level_at(words, behind)?;
    // Many lines like "thinking: high" are pasted settings.
    let done = if verb.is_some() { ends(words, end) } else { alone(words, end) && words.iter().filter(|w| *w == ":").count() < 3 };
    done.then_some(((Whose::Unnamed, Some(level)), end))
}

/// Whether the sentence around the wish asks, reports, compares or says no.
fn only_talks(words: &[String], start: usize, end: usize) -> bool {
    let (near, wide, behind) = (before(words, start, 5), before(words, start, 12), after(words, end, 4));
    let reported = [&NOT[..], &ASKS, &TOLD].iter().any(|kind| any_of(near, kind)) || any_of(behind, &["yesterday", "earlier"]);
    let weighed = any_of(before(words, start, 8), &WEIGHS) || any_of(behind, &WEIGHS) || any_of(behind, &["or"]);
    // "If it fails, use max thinking" is about later.
    let later = wide.iter().position(|word| ["if", "when", "unless"].contains(&word.as_str())).is_some_and(|at| any_of(&wide[at..], &[","]));
    let advice = is(words, end, &["for"]) && any_of(behind, &ADVICE);
    // "we use", "people always use", "I am using", "should I use".
    let subject = before(words, start, 4).iter().rev().find(|word| !OFTEN.contains(&word.as_str()));
    let statement = subject.is_some_and(|word| SOMEONE.contains(&word.as_str()) || BEING.contains(&word.as_str()))
        || any_of(before(words, start, 3), &SOMEONE) && !any_of(near, &WISHES);
    reported || weighed || later || advice || statement || for_something_made(words, start) || asks(words, near, end)
}

fn for_something_made(words: &[String], start: usize) -> bool {
    let part = before(words, start, 8).rsplit(|word| word == ",").next().unwrap_or_default();
    let thing = part.iter().rposition(|word| RUNS.contains(&word.as_str()) || SHOWS.contains(&word.as_str()));
    thing.is_some_and(|at| at + 1 == part.len() && RUNS.contains(&part[at].as_str()) || any_of(&part[at + 1..], &LEADS_ON))
}

/// A question changes nothing, unless it is a polite order.
fn asks(words: &[String], near: &[String], end: usize) -> bool {
    let polite = near.windows(2).any(|two| ["can", "could", "would"].contains(&two[0].as_str()) && two[1] == "you");
    let next_stop = words[end..].iter().take(13).find(|w| *w == "?" || *w == ".");
    !polite && next_stop.is_some_and(|stop| stop == "?")
}

/// "use Claude with high thinking": the level belongs to a model that Eva does not know here.
fn of_an_unknown_model(words: &[String], start: usize) -> bool {
    let near = before(words, start, 6);
    let Some(verb) = near.iter().rposition(|w| ["use", "using", "with", "switch", "model", "models", "agent"].contains(&w.as_str())) else {
        return false;
    };
    let between = &near[verb + 1..];
    ["model", "models", "agent"].contains(&near[verb].as_str()) || between.iter().any(|w| !FILL.contains(&w.as_str()) && w != "and" && w != ",")
}

fn wish_at(words: &[String], start: usize, names: &Names) -> Option<Wish> {
    let verb = words.get(start).map(String::as_str).filter(|word| DO.contains(word) || PLACE.contains(word));
    if verb.is_none() && (!starts(words, start) || start > 0 && words[start - 1] == ",") {
        return None;
    }
    let from = start + usize::from(verb.is_some());
    // "set thinking to high" needs its noun at once, "use it with high thinking" may fill in words.
    for at in from..=skip(words, from, &FILL, if verb.is_some() { 4 } else { 0 }) {
        let model = model_wish(words, at, names, verb);
        let found = match model {
            Some(found) => Some(found),
            None => level_wish(words, at, start, verb)
                .filter(|_| !verb.is_some_and(|verb| PLACE.contains(&verb)) || !of_an_unknown_model(words, start)),
        };
        if let Some((wish, end)) = found {
            return (!only_talks(words, start, end)).then_some(wish);
        }
    }
    None
}

/// A quick look before the names of all models are read.
pub(crate) fn may_ask(text: &str) -> bool {
    let words = words(text);
    (0..words.len()).any(|at| level_at(&words, at).is_some() || is(&words, at, &["use", "switch", "change"]))
        || words.windows(2).any(|two| ["with", "using", "run"].contains(&two[0].as_str())) && any_of(&words, &["as"])
}

fn one<T: PartialEq + Copy>(all: impl Iterator<Item = T>) -> Option<T> {
    let all: Vec<T> = all.collect();
    all.first().copied().filter(|first| all.iter().all(|other| other == first))
}

/// What the person asks for in `text`. Two different wishes are no wish.
pub(crate) fn asked(text: &str, names: &Names) -> Asked {
    let words = words(text);
    let wishes: Vec<Wish> = (0..words.len()).filter_map(|at| wish_at(&words, at, names)).collect();
    let own_named = wishes.iter().any(|(whose, _)| *whose == Whose::Own);
    let level = one(wishes.iter().filter(|(whose, _)| !matches!(whose, Whose::Other(_))).filter_map(|(_, level)| *level));
    let other = one(wishes.iter().filter_map(|(whose, level)| match whose {
        Whose::Other(place) if !own_named => Some((*place, *level)),
        _ => None,
    }));
    Asked { level, other }
}

//! "fact check the claims", "research the market", "with sources": a text that must name its sources.
use super::*;

/// "the research page", "the claims table": a thing that is only called so.
const A_THING: [&str; 38] = [
    "page", "tool", "tools", "agent", "agents", "button", "module", "function", "file", "files", "folder", "directory", "bot", "code",
    "component", "tab", "api", "class", "app", "team", "assistant", "feature", "endpoint", "table", "test", "tests", "screen", "view", "panel",
    "service", "field", "column", "branch", "repo", "project", "promptset", "script", "map",
];
const NOT: [&str; 6] = ["no", "not", "dont", "without", "skip", "never"];
const GIVES: [&str; 13] = [
    "with", "give", "add", "cite", "list", "include", "name", "show", "provide", "link", "need", "want", "your",
];

fn wants(words: &[String], at: usize) -> bool {
    let near = before(words, at, 4);
    if any_of(near, &NOT) || is(words, at + 1, &A_THING) {
        return false;
    }
    let of = |any: &[&str]| any_of(near, any);
    match words[at].as_str() {
        "research" | "factcheck" | "factchecking" => true,
        "check" | "checks" | "checking" | "checked" => at > 0 && matches!(words[at - 1].as_str(), "fact" | "facts"),
        "claim" | "claims" | "facts" | "statements" => of(&["check", "verify", "confirm", "prove"]),
        "sources" | "references" | "citations" => of(&GIVES) && !is(words, at - 1, &["data", "event", "log", "open", "power", "light"]),
        _ => false,
    }
}

/// Whether the person asks for research, a fact check or sources.
pub(crate) fn wants_sources(text: &str) -> bool {
    let words = words(text);
    (0..words.len()).any(|at| wants(&words, at))
}

//! Per-message words that turn helpers (`swarm`, `orchestrate`, "several agents", …) or deeper
//! thinking (`ultrathink`) on. Only the current author's own prose is scanned: never code marks,
//! file names, links, XML/HTML tags, or quoted/pasted blocks.

use eva_router::{Lane, LaneKind};
use std::ops::Range;

/// The choice that leaves the effort level to the model itself.
const MODELS_OWN: &str = "default";

/// A directive word or phrase found in a person's message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    Swarm,
    Ultrathink,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Directives {
    pub workers: bool,
    pub deep: bool,
}

/// Find every directive word or phrase in `text`, with its byte range in `text`.
///
/// Matches any letter case, and skips code spans, fenced code blocks, HTML comments and tag blocks,
/// markdown blockquotes, markdown links, URLs, file paths, flags and identifiers.
pub fn words(text: &str) -> Vec<(Range<usize>, Word)> {
    let mut found = Vec::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut at_line_start = true;
    let mut prev: Option<Token<'_>> = None;
    let mut gap_broken = true;

    while i < len {
        // Horizontal whitespace on the current line.
        if matches!(bytes[i], b' ' | b'\t') {
            i += 1;
            continue;
        }
        // Line breaks. A blank line breaks two-word phrases.
        if bytes[i] == b'\n' || bytes[i] == b'\r' {
            let mut newlines = 0usize;
            while i < len && matches!(bytes[i], b'\n' | b'\r' | b' ' | b'\t') {
                if bytes[i] == b'\n' {
                    newlines += 1;
                }
                i += 1;
            }
            at_line_start = true;
            if newlines > 1 {
                gap_broken = true;
                prev = None;
            }
            continue;
        }
        // Markdown blockquote line: `> ...`
        if at_line_start && bytes[i] == b'>' {
            i = skip_to_line_end(bytes, i);
            at_line_start = true;
            gap_broken = true;
            prev = None;
            continue;
        }
        at_line_start = false;

        let rest = &text[i..];

        // HTML comment: `<!-- ... -->`
        if rest.starts_with("<!--") {
            i = rest[4..].find("-->").map_or(len, |end| i + 4 + end + 3);
            gap_broken = true;
            prev = None;
            continue;
        }

        // Inline code span or fenced code block: `` `...` `` or `~~~...~~~`
        if bytes[i] == b'`' || rest.starts_with("~~~") {
            let delim = bytes[i];
            let width = rest.bytes().take_while(|&b| b == delim).count();
            let marker = &rest[..width];
            i = rest[width..].find(marker).map_or(len, |end| i + width + end + width);
            gap_broken = true;
            prev = None;
            continue;
        }

        // XML/HTML tag block: `<tag ...> ... </tag>` (including `<piped_text>...</piped_text>`).
        if bytes[i] == b'<'
            && bytes.get(i + 1).is_some_and(|b| b.is_ascii_alphabetic() || *b == b'/')
        {
            if let Some(after) = skip_tag_block(text, i) {
                i = after;
                gap_broken = true;
                prev = None;
                continue;
            }
        }

        // Markdown link: `[label](target)` on one line.
        if bytes[i] == b'[' {
            if let Some(after) = skip_markdown_link(text, i) {
                i = after;
                gap_broken = true;
                prev = None;
                continue;
            }
        }

        // Read one whitespace-delimited raw token (stopping before `<`, `` ` ``, or `~`).
        let start = i;
        while i < len {
            let ch = text[i..].chars().next().unwrap();
            if ch.is_whitespace() || matches!(ch, '<' | '`' | '~') {
                break;
            }
            i += ch.len_utf8();
        }
        if i == start {
            i += text[i..].chars().next().unwrap().len_utf8();
            gap_broken = true;
            prev = None;
            continue;
        }

        let raw = &text[start..i];
        let Some(tok) = clean_token(raw, start) else {
            gap_broken = true;
            prev = None;
            continue;
        };

        // Check two-word swarm phrases first.
        if !gap_broken && !tok.leading_punct {
            if let Some(first) = prev {
                if !first.trailing_punct
                    && is_agent_modifier(first.text)
                    && tok.text.eq_ignore_ascii_case("agents")
                {
                    found.push((first.start..tok.end, Word::Swarm));
                    prev = None;
                    gap_broken = true;
                    continue;
                }
            }
        }

        if is_single_swarm(tok.text) {
            found.push((tok.start..tok.end, Word::Swarm));
            prev = None;
            gap_broken = true;
        } else if tok.text.eq_ignore_ascii_case("ultrathink") {
            found.push((tok.start..tok.end, Word::Ultrathink));
            prev = None;
            gap_broken = true;
        } else {
            prev = Some(tok);
            gap_broken = false;
        }
    }

    found
}

#[derive(Clone, Copy)]
struct Token<'a> {
    start: usize,
    end: usize,
    text: &'a str,
    leading_punct: bool,
    trailing_punct: bool,
}

fn clean_token(raw: &str, raw_start: usize) -> Option<Token<'_>> {
    let lead_trimmed = raw.trim_start_matches(['(', '[']);
    let lead_len = raw.len() - lead_trimmed.len();
    let trimmed = lead_trimmed.trim_end_matches(['.', ',', ':', ';', '!', '?', ')', ']']);
    let trail_len = lead_trimmed.len() - trimmed.len();
    if trimmed.is_empty() {
        return None;
    }
    // Reject anything that looks like a file name, path, URL, flag, model slug or identifier.
    if !trimmed.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let start = raw_start + lead_len;
    let end = start + trimmed.len();
    Some(Token {
        start,
        end,
        text: trimmed,
        leading_punct: lead_len > 0,
        trailing_punct: trail_len > 0,
    })
}

fn is_single_swarm(word: &str) -> bool {
    word.eq_ignore_ascii_case("swarm")
        || word.eq_ignore_ascii_case("orchestrate")
        || word.eq_ignore_ascii_case("subagents")
}

fn is_agent_modifier(word: &str) -> bool {
    word.eq_ignore_ascii_case("several")
        || word.eq_ignore_ascii_case("more")
        || word.eq_ignore_ascii_case("multiple")
        || word.eq_ignore_ascii_case("parallel")
}

fn skip_to_line_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'\n' {
        i += 1;
    }
    i
}

/// Skip an HTML/XML tag block `<name ...>...</name>` (supporting nesting). Returns `None` if `<`
/// is not closed by `>`.
fn skip_tag_block(text: &str, start: usize) -> Option<usize> {
    let rest = &text[start + 1..];
    let gt = rest.find('>')?;
    let tag = &rest[..gt];
    let mut pos = start + 1 + gt + 1;
    let name = tag.trim_start_matches('/').split_whitespace().next().unwrap_or("");
    if tag.starts_with('/')
        || tag.ends_with('/')
        || matches!(name, "br" | "hr" | "img" | "input")
        || name.is_empty()
    {
        return Some(pos);
    }
    let mut depth = 1usize;
    while pos < text.len() && depth > 0 {
        let Some(rel) = text[pos..].find('<') else {
            return Some(text.len());
        };
        let open = pos + rel;
        let after_lt = &text[open + 1..];
        if after_lt.starts_with("!--") {
            pos = after_lt[3..].find("-->").map_or(text.len(), |end| open + 4 + end + 3);
            continue;
        }
        let Some(close_rel) = after_lt.find('>') else {
            return Some(text.len());
        };
        let inner = &after_lt[..close_rel];
        pos = open + 1 + close_rel + 1;
        let inner_name = inner.trim_start_matches('/').split_whitespace().next().unwrap_or("");
        if inner_name.eq_ignore_ascii_case(name) {
            if inner.starts_with('/') {
                depth -= 1;
            } else if !inner.ends_with('/') {
                depth += 1;
            }
        }
    }
    Some(pos)
}

/// Skip a single-line markdown link `[text](url)`.
fn skip_markdown_link(text: &str, start: usize) -> Option<usize> {
    let rest = &text[start + 1..];
    let line_end = rest.find('\n').unwrap_or(rest.len());
    let line = &rest[..line_end];
    let close_bracket = line.find("](")?;
    let after_paren = &line[close_bracket + 2..];
    let close_paren = after_paren.find(')')?;
    Some(start + 1 + close_bracket + 2 + close_paren + 1)
}

/// The highest thinking level that the model of `lane` is known to take, for `ultrathink`. A
/// person's own server that did not say what it takes keeps the level of the lane, or else the
/// model's own.
pub fn deepest(lane: &Lane) -> Option<&'static str> {
    let own = match &lane.kind {
        LaneKind::OpenAi { model, .. } if eva_turns::on_own_server(lane) => {
            Some((lane.kind.service_url().to_string(), model.trim().to_string()))
        }
        _ => None,
    };
    let Some((address, model)) = own else {
        return eva_turns::lane_levels(lane).last().copied();
    };
    match eva_turns::offered_levels(&eva_turns::known_thinking(&address, &model)) {
        Some(levels) => levels.last().copied(),
        None => lane.limits.thinking_level.is_empty().then_some(MODELS_OWN),
    }
}

impl Directives {
    /// Parse directives from the person's own new message.
    pub fn parse(text: &str) -> Self {
        Self::from_words(words(text))
    }

    /// Parse directives while ignoring any pasted/folded byte ranges in `skip`.
    pub fn parse_without(text: &str, skip: &[(usize, usize)]) -> Self {
        if skip.is_empty() {
            return Self::parse(text);
        }
        let filtered = words(text).into_iter().filter(|(range, _)| {
            !skip.iter().any(|&(s, e)| range.start < e && s < range.end)
        });
        Self::from_words(filtered)
    }

    fn from_words(found: impl IntoIterator<Item = (Range<usize>, Word)>) -> Self {
        let mut mode = Self::default();
        for (_, word) in found {
            match word {
                Word::Swarm => mode.workers = true,
                Word::Ultrathink => mode.deep = true,
            }
        }
        mode
    }

    pub fn apply(&self, lanes: &mut [Lane], selected: Option<&str>) {
        if !self.deep {
            return;
        }
        for lane in lanes {
            let explicit = selected.is_some_and(|s| {
                s.starts_with("thinking:")
                    || s.strip_prefix("lane:")
                        .and_then(|v| v.rsplit_once(':'))
                        .is_some_and(|(id, _)| id == lane.id)
            });
            // Preserve a deliberate per-message choice. Never change providers
            // or send an effort setting to a server that isn't known to take one.
            if let (false, Some(level)) = (explicit, deepest(lane)) {
                lane.limits.thinking_level = level.to_string();
            }
        }
    }

    /// Instruction for Eva Native Chat in the daemon.
    pub fn instruction(&self, editing: bool, team: bool) -> String {
        let mut s = String::new();
        if self.deep {
            s.push_str("\nCheck assumptions, edge cases and failure modes carefully. Verify the result against the request. Report the evidence concisely without exposing private reasoning.");
        }
        if editing {
            s.push_str("\nYou can request project edits and terminal commands in this folder. Use the actual file and command tools, asking for permission through the tool gate. Do not send this project to another agent or start a separate run unless requested. Work through implementation, tests and fixes before replying.");
        }
        if team {
            s.push_str("\nCoordinate the request with the task tool. Identify the shared interface and dependencies first. Delegate independent parts together in one batch, with a precise assignment and enough context per worker. Workers use their configured model and can inspect the same project. They cannot change files, run commands or delegate. Review their results, integrate the work yourself where permitted and verify it. If a worker fails, handle the gap. Only report workers and checks that actually ran.");
        } else if self.workers {
            s.push_str("\nIndependent workers are unavailable in this mode. Work within your current permissions and explain that no workers ran.");
        }
        s
    }

    /// Per-message instruction for the folder chat and `eva run`.
    pub fn folder_instruction(&self) -> String {
        let mut parts = Vec::new();
        if self.workers {
            parts.push(
                "Split the work into independent parts and send them out in one `task` call. \
                 Give each helper a short `name`, a clear goal, what to separate (what it saw itself, \
                 what a source claims, and what stays unknown), and which evidence to bring \
                 (addresses, file and line, exact numbers). Compare the reports when they come back, \
                 name any contradictions, check the important ones yourself, and write one result.",
            );
        }
        if self.deep {
            parts.push(
                "Check your assumptions, edge cases and failure modes carefully before answering, \
                 and verify the important claims against what you saw.",
            );
        }
        parts.join("\n")
    }

    /// One plain line for the screen saying what is on for this message. `None` when nothing is on.
    pub fn notice(&self, deepest_level: Option<&str>, max_helpers: usize) -> Option<String> {
        let level = deepest_level.filter(|l| !l.is_empty() && *l != MODELS_OWN);
        match (self.workers, self.deep, level, max_helpers) {
            (false, false, _, _) => None,
            (true, false, _, 0) => Some("Swarm: helpers are not available here.".into()),
            (true, false, _, n) => Some(format!(
                "Swarm: up to {n} helpers work on this message."
            )),
            (false, true, Some(level), _) => Some(format!(
                "Ultrathink: thinking at {level} for this message."
            )),
            (false, true, None, _) => Some(
                "Ultrathink: checking assumptions more carefully for this message.".into(),
            ),
            (true, true, Some(level), 0) => Some(format!(
                "Swarm and ultrathink: helpers are not available here; thinking at {level} for this message."
            )),
            (true, true, Some(level), n) => Some(format!(
                "Swarm and ultrathink: up to {n} helpers, thinking at {level} for this message."
            )),
            (true, true, None, 0) => Some(
                "Swarm and ultrathink: helpers are not available here.".into(),
            ),
            (true, true, None, n) => Some(format!(
                "Swarm and ultrathink: up to {n} helpers work on this message."
            )),
        }
    }

    /// Whether [`Self::notice`] tells the person something they cannot already see from coloured
    /// words in the sent message: a concrete thinking level, or that helpers are not available.
    pub fn notice_adds_fact(&self, deepest_level: Option<&str>, max_helpers: usize) -> bool {
        let level = deepest_level.filter(|l| !l.is_empty() && *l != MODELS_OWN);
        (self.deep && level.is_some()) || (self.workers && max_helpers == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane(kind: serde_json::Value) -> Lane {
        let mut lane = serde_json::json!({"id":"demo","label":"","enabled":true,"purposes":[],
            "limits":{"timeout_secs":60,"thinking_level":"low"},"read_only":false});
        lane.as_object_mut().unwrap().extend(kind.as_object().unwrap().clone());
        serde_json::from_value(lane).unwrap()
    }

    #[test]
    fn thinking_deeply_uses_the_best_level_the_model_has() {
        let vertex = |model: &str| {
            lane(serde_json::json!({"kind":{"kind":"vertex",
                "project_id":"demo-project","location":"global","model":model,"fast_model":""}}))
        };
        let server = lane(serde_json::json!({"kind":{"kind":"open_ai",
            "base_url":"http://127.0.0.1:8080/v1","model":"demo"}}));
        let deep = Directives { deep: true, workers: false };
        let after = |selected: Option<&str>| {
            let mut lanes = [vertex("gemini-4-neon"), vertex("gemini-4-argon"), server.clone()];
            deep.apply(&mut lanes, selected);
            lanes.map(|lane| lane.limits.thinking_level)
        };
        assert_eq!(after(None), ["xhigh", "high", "low"]);
        assert_eq!(after(Some("lane:demo")), ["xhigh", "high", "low"]);
        assert_eq!(after(Some("lane:demo:medium")), ["low", "low", "low"]);
        assert_eq!(after(Some("thinking:low")), ["low", "low", "low"]);
    }

    #[test]
    fn standalone_words_and_phrases_match_in_any_case() {
        assert_eq!(
            Directives::parse("Please orchestrate: build it and ultrathink!"),
            Directives { workers: true, deep: true }
        );
        for s in [
            "swarm, check this",
            "SWARM this repo",
            "Orchestrate the audit",
            "Use SUBAGENTS to check",
            "Use several agents to compare",
            "Can we run More Agents on this?",
            "Split with (multiple agents).",
            "Try parallel agents please",
            "Read `swarm.sh` then orchestrate.",
        ] {
            assert!(Directives::parse(s).workers, "{s}");
        }
        for s in ["ultrathink", "Ultrathink", "ULTRATHINK!", "(UltraThink)"] {
            assert!(Directives::parse(s).deep, "{s}");
        }
    }

    #[test]
    fn words_returns_exact_byte_ranges() {
        let text = "Use Parallel Agents and ULTRATHINK!";
        let found = words(text);
        let slices: Vec<(&str, Word)> = found.iter().map(|(r, w)| (&text[r.clone()], *w)).collect();
        assert_eq!(
            slices,
            [("Parallel Agents", Word::Swarm), ("ULTRATHINK", Word::Ultrathink)]
        );
    }

    #[test]
    fn ignores_code_filenames_links_tags_and_quoted_blocks() {
        for s in [
            "my-swarm",
            "ultrathink.rs",
            "/orchestrate",
            "swarm_id",
            "`orchestrate`",
            "```text\nswarm\n```",
            "~~~\nultrathink\n~~~",
            "<data>orchestrate <span>swarm</span></data>",
            "<piped_text>\nuse several agents\n</piped_text>",
            "<!-- swarm -->",
            "http://host/swarm",
            "https://example.com/ultrathink",
            "model/llama-muse-swarm",
            "orchestrated",
            "openrouter/team:ultrathink",
            "```\nswarm",
            "> use swarm and ultrathink",
            "  > parallel agents",
            "[use several agents](https://example.com)",
            "\"swarm\"",
            "several. agents",
            "several\n\nagents",
        ] {
            assert_eq!(Directives::parse(s), Directives::default(), "{s}");
        }
    }

    #[test]
    fn pasted_folds_are_ignored() {
        let text = "Check this:\nswarm and ultrathink";
        let fold = (12, text.len());
        assert_eq!(Directives::parse_without(text, &[fold]), Directives::default());
        assert_eq!(
            Directives::parse_without("swarm: check pasted ultrathink", &[(20, 30)]),
            Directives { workers: true, deep: false }
        );
    }

    #[test]
    fn notice_adds_fact_only_for_a_concrete_level_or_unavailable_helpers() {
        let swarm = Directives { workers: true, deep: false };
        let deep = Directives { workers: false, deep: true };
        let both = Directives { workers: true, deep: true };

        assert!(!swarm.notice_adds_fact(None, 4));
        assert!(!deep.notice_adds_fact(None, 4));
        assert!(!deep.notice_adds_fact(Some("default"), 4));
        assert!(!both.notice_adds_fact(None, 4));
        assert!(!both.notice_adds_fact(Some("default"), 4));

        assert!(deep.notice_adds_fact(Some("high"), 4));
        assert!(both.notice_adds_fact(Some("xhigh"), 4));
        assert!(swarm.notice_adds_fact(None, 0));
        assert!(both.notice_adds_fact(None, 0));
        assert_eq!(
            swarm.notice(None, 0).as_deref(),
            Some("Swarm: helpers are not available here.")
        );
    }
}

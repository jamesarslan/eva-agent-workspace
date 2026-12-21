//! Per-message options for Eva Native. Only the current author's prose can
//! request workers. No keywords in history or tool results are interpreted.
use eva_router::{Lane, LaneKind};

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Directives {
    pub workers: bool,
    pub deep: bool,
}

impl Directives {
    pub fn parse(text: &str) -> Self {
        let mut mode = Self::default();
        let mut rest = text;
        let mut tags = Vec::new();
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix("<!--") {
                rest = after.split_once("-->").map_or("", |(_, tail)| tail);
                continue;
            }
            if rest.starts_with('\x60') || rest.starts_with("~~~") {
                let delimiter = rest.as_bytes()[0];
                let width = rest.bytes().take_while(|&b| b == delimiter).count();
                rest = rest[width..].split_once(&rest[..width]).map_or("", |(_, tail)| tail);
                continue;
            }
            if rest.starts_with('<') && rest.as_bytes().get(1).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'/') {
                let Some((tag, tail)) = rest[1..].split_once('>') else { break };
                let name = tag.trim_start_matches('/').split_whitespace().next().unwrap_or("");
                if tag.starts_with('/') {
                    if tags.last() == Some(&name) { tags.pop(); }
                } else if !tag.ends_with('/') && !matches!(name, "br" | "hr" | "img" | "input") {
                    tags.push(name);
                }
                rest = tail;
                continue;
            }
            let word = rest.split(|c: char| c.is_whitespace() || matches!(c, '<' | '\x60' | '~')).next().unwrap_or("");
            if word.is_empty() {
                rest = &rest[rest.chars().next().unwrap().len_utf8()..];
                continue;
            }
            if tags.is_empty() {
                // A filename, flag, URL or model slug is never a request.
                let token = word.trim_start_matches(['(', '[', '"', '\'', '“', '‘'])
                    .trim_end_matches(['.', ',', ':', ';', '!', '?', ')', ']', '"', '\'', '”', '’']);
                match token {
                    "orchestrate" | "swarm" => mode.workers = true,
                    "ultrathink" => mode.deep = true,
                    _ => {}
                }
            }
            rest = &rest[word.len()..];
        }
        mode
    }

    pub fn apply(&self, lanes: &mut [Lane], selected: Option<&str>) {
        if !self.deep { return; }
        for lane in lanes {
            if !matches!(lane.kind, LaneKind::Vertex { .. }) { continue; }
            let explicit = selected.is_some_and(|s| s.starts_with("thinking:") ||
                s.strip_prefix("lane:").and_then(|v| v.rsplit_once(':')).is_some_and(|(id, _)| id == lane.id));
            // Preserve a deliberate per-message choice. Never change providers
            // or send a provider-specific setting to a generic model server.
            if !explicit && !matches!(lane.limits.thinking_level.as_str(), "xhigh" | "max") {
                lane.limits.thinking_level = "high".into();
            }
        }
    }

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
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_standalone_current_prompt_words_enable_parallel_work() {
        assert_eq!(Directives::parse("Please orchestrate: build it and ultrathink!"),
            Directives { workers: true, deep: true });
        assert!(Directives::parse("swarm, check this").workers);
        for s in ["my-swarm", "ultrathink.rs", "/orchestrate", "Ultrathink", "swarm_id",
            "\x60orchestrate\x60", "\x60\x60\x60text\nswarm\n\x60\x60\x60", "~~~\nultrathink\n~~~",
            "<data>orchestrate <span>swarm</span></data>", "<!-- swarm -->", "http://host/swarm",
            "model/llama-muse-swarm", "orchestrated", "openrouter/team:ultrathink", "\x60\x60\x60\nswarm"] {
            assert_eq!(Directives::parse(s), Directives::default(), "{s}");
        }
        assert!(Directives::parse("Read \x60swarm.sh\x60 then orchestrate.").workers);
    }
}

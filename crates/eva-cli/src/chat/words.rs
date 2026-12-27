//! Words and phrases in a message that do something, shown in colour while typing and after sending.

use eva_helpers::Word;
use eva_tui::{Effect, Mark};

/// The recognised words and phrases in `text`, without those that touch a range in `pasted`.
pub(crate) fn marks(text: &str, pasted: &[(usize, usize)]) -> Vec<Mark> {
    eva_helpers::words(text)
        .into_iter()
        .filter(|(range, _)| !pasted.iter().any(|&(a, b)| range.start < b && a < range.end))
        .map(|(range, word)| Mark {
            from: range.start,
            to: range.end,
            effect: match word {
                Word::Ultrathink => Effect::DeepThink,
                Word::Swarm => Effect::Helpers,
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found<'a>(text: &'a str, pasted: &[(usize, usize)]) -> Vec<(&'a str, Effect)> {
        marks(text, pasted).into_iter().map(|m| (&text[m.from..m.to], m.effect)).collect()
    }

    #[test]
    fn matches_words_and_phrases_in_any_case_on_whole_word_boundaries() {
        let text = "Please ULTRATHINK, then Swarm, Orchestrate or Subagents with Several Agents.";
        assert_eq!(
            found(text, &[]),
            [
                ("ULTRATHINK", Effect::DeepThink),
                ("Swarm", Effect::Helpers),
                ("Orchestrate", Effect::Helpers),
                ("Subagents", Effect::Helpers),
                ("Several Agents", Effect::Helpers),
            ]
        );
        assert!(found("ultrathinking swarm_mode pre-swarm orchestrated several-agents", &[]).is_empty());
    }

    #[test]
    fn skips_code_file_names_links_and_pasted_blocks() {
        let cases = [
            "run `ultrathink` now",
            "use ``swarm`` here",
            "```\nultrathink\nswarm\n```",
            "~~~\norchestrate\n~~~",
            "check src/swarm.rs and ultrathink.md",
            "open https://example.com/ultrathink and www.swarm.example",
            "read [swarm guide](https://example.com/a)",
            "email swarm@example.com or @swarm or /swarm or foo::orchestrate",
            "call ultrathink()",
        ];
        for text in cases {
            assert!(found(text, &[]).is_empty(), "should not match in: {text}");
        }
        let mixed = "check src/swarm.rs then ultrathink about `orchestrate` with parallel agents";
        assert_eq!(found(mixed, &[]), [("ultrathink", Effect::DeepThink), ("parallel agents", Effect::Helpers)]);

        let pasted = "see ultrathink and swarm";
        assert_eq!(found(pasted, &[(4, 14)]), [("swarm", Effect::Helpers)]);
    }
}

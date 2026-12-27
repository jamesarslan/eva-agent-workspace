//! What is known about kinds of models, for a service that does not say it. Only the beginning of a
//! name counts, so a new version of a kind is covered. The numbers are what the makers publish, and
//! where the versions differ, the smaller one. A service can still hold less, so it is a guess.

use eva_router::gemini_effort_levels;

/// What the models with this beginning of a name share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Family {
    pub name: &'static str,
    pub context: usize,
    pub efforts: &'static [&'static str],
}

const fn family(name: &'static str, context: usize, efforts: &'static [&'static str]) -> Family {
    Family { name, context, efforts }
}

const THREE: &[&str] = &["low", "medium", "high"];
const FOUR: &[&str] = &["low", "medium", "high", "xhigh"];
const FIVE: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const NONE: &[&str] = &[];

/// The longest beginning that fits decides.
const FAMILIES: &[Family] = &[
    family("claude", 200_000, NONE),
    family("claude-opus-5", 1_000_000, NONE),
    family("claude-sonnet-5", 1_000_000, NONE),
    family("claude-haiku-5", 1_000_000, NONE),
    family("claude-fable", 1_000_000, NONE),
    family("gpt-6", 1_050_000, FIVE),
    family("gpt-5.6", 1_050_000, FIVE),
    family("gpt-5.5", 1_050_000, FOUR),
    family("gpt-5.4", 400_000, FOUR),
    family("gpt-5.2", 400_000, FOUR),
    family("gpt-5", 400_000, THREE),
    family("gpt-5-chat", 128_000, NONE),
    family("gpt-4.1", 1_047_576, NONE),
    family("gpt-4o", 128_000, NONE),
    family("gpt-oss", 131_072, THREE),
    family("o3", 200_000, THREE),
    family("o4-mini", 200_000, THREE),
    family("gemini", 1_048_576, NONE),
    family("gemma-3", 131_072, NONE),
    family("gemma-4", 131_072, NONE),
    family("deepseek", 128_000, NONE),
    family("deepseek-v4", 1_000_000, &["low", "high", "max"]),
    family("deepseek-flash", 1_000_000, &["low", "high", "max"]),
    family("grok", 131_072, NONE),
    family("grok-4", 256_000, THREE),
    family("grok-4.6", 500_000, FOUR),
    family("grok-4.7", 500_000, FOUR),
    family("kimi", 262_144, NONE),
    family("kimi-k3", 1_048_576, &["low", "high", "max"]),
    family("qwen", 131_072, NONE),
    family("qwen3-coder", 262_144, NONE),
    family("glm-4", 131_072, NONE),
    family("glm-5", 202_752, NONE),
    family("glm-5.3", 1_048_576, &["low", "medium", "high", "max"]),
    family("minimax", 204_800, NONE),
    family("llama", 131_072, NONE),
    family("mistral", 131_072, NONE),
    family("codestral", 131_072, NONE),
    family("devstral", 131_072, NONE),
    family("magistral", 131_072, NONE),
    family("nemotron", 131_072, NONE),
    family("command", 128_000, NONE),
];

/// The kind of `model`, with or without the name of its maker in front.
pub fn of(model: &str) -> Option<&'static Family> {
    let name = model.trim().to_ascii_lowercase();
    let name = name.rsplit('/').next().unwrap_or_default();
    let canonical = match name {
        "opus" => "claude-opus-5",
        "sonnet" => "claude-sonnet-5",
        "haiku" => "claude-haiku-5",
        "fable" => "claude-fable",
        other => other,
    };
    FAMILIES.iter().filter(|family| canonical.starts_with(family.name)).max_by_key(|family| family.name.len())
}

/// The effort levels of `model` at a service that takes one and does not say which ones. Anthropic
/// says it for every model.
pub(super) fn levels(address: &str, model: &str) -> Vec<&'static str> {
    if address.contains("://generativelanguage.googleapis.com") {
        // In this style of request Google takes these three at most, for its own models.
        let own = of(model).filter(|family| family.name == "gemini").map(|_| gemini_effort_levels(model));
        return own.unwrap_or_default().iter().copied().filter(|level| THREE.contains(level)).collect();
    }
    of(model).map(|family| family.efforts.to_vec()).unwrap_or_default()
}

/// The longest answer of `model` where OpenAI answers itself. It says that nowhere in its list, and
/// refuses a request for more. Its models that think can all write more than Eva asks for.
pub fn longest_answer(model: &str) -> Option<u64> {
    const KNOWN: &[(&str, Option<u64>)] = &[("gpt-4.1", Some(32_768)), ("gpt-4o", Some(16_384)), ("gpt-4o-2024-05-13", None)];
    let name = model.trim().to_ascii_lowercase();
    KNOWN.iter().filter(|(start, _)| name.starts_with(start)).max_by_key(|(start, _)| start.len())?.1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_closest_kind_decides() {
        let context = |model| of(model).map(|family| family.context);
        assert_eq!(context("anthropic/claude-opus-5-6"), Some(1_000_000));
        assert_eq!(context("claude-3-haiku"), Some(200_000));
        assert_eq!(context("GPT-6.2-sol"), Some(1_050_000));
        assert_eq!(context("openai/gpt-oss-120b:free"), Some(131_072));
        assert_eq!(context("demo-7b"), None);
    }

    #[test]
    fn levels_follow_the_service_too() {
        let openai = "https://api.openai.com/v1";
        assert_eq!(levels(openai, "gpt-6-luna"), FIVE);
        assert_eq!(levels(openai, "gpt-5-mini"), THREE);
        assert!(levels(openai, "gpt-4o").is_empty());
        assert!(levels("https://api.anthropic.com/v1", "claude-opus-5-6").is_empty());
        assert_eq!(levels("https://generativelanguage.googleapis.com/v1beta/openai", "gemini-4-neon"), THREE);
        assert!(levels("https://generativelanguage.googleapis.com/v1beta/openai", "demo-7b").is_empty());
        assert!(levels("https://api.together.ai/v1", "demo-7b").is_empty());
    }
}

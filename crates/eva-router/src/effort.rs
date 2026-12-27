//! Which effort levels each model or endpoint takes. One table for the request, the menus and
//! the saved settings, so a level that is offered is also the level that is sent.

/// Every level Eva knows, weakest first.
pub const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The `thinkingLevel` values a Gemini model accepts, weakest first. Gemini 2.5 and older take
/// a token budget instead, so they have none.
pub fn gemini_effort_levels(model: &str) -> &'static [&'static str] {
    let name = model.trim().to_ascii_lowercase();
    let name = name.rsplit('/').next().unwrap_or_default();
    let is = |families: &[&str]| families.iter().any(|family| name.starts_with(family));
    if is(&["gemini-4-neon", "gemini-4-hydrogen", "gemini-4-helium", "gemini-helium"]) {
        &["low", "medium", "high", "xhigh"]
    } else if is(&["gemini-1", "gemini-2"]) {
        &[]
    } else if is(&["gemini-3"]) && name.contains("-pro") {
        &["low", "high"]
    } else {
        &["low", "medium", "high"]
    }
}

/// The level a Gemini model uses when a request names none. Empty when Google's documentation, as Eva
/// knows it, does not say.
pub fn gemini_own_level(model: &str) -> &'static str {
    let name = model.trim().to_ascii_lowercase();
    let name = name.rsplit('/').next().unwrap_or_default();
    if name.starts_with("gemini-4-neon") { "high" } else { "" }
}

/// The `reasoning_effort` values an OpenAI-compatible endpoint is known to accept. Empty for any
/// other endpoint: its models may ignore the field or refuse the request.
pub fn openai_effort_levels(base_url: &str) -> &'static [&'static str] {
    match base_url.trim().trim_end_matches('/') {
        "https://openrouter.ai/api/v1" => &EFFORT_LEVELS,
        "https://api.deepseek.com/v1" | "https://api.deepseek.com" => &["low", "high", "max"],
        "https://api.x.ai/v1" => &["low", "medium", "high", "xhigh"],
        _ => &[],
    }
}

/// Hosted services that Eva uses at the model's own effort. What they accept differs by model, so
/// Eva offers no level for them.
const AUTOMATIC_ONLY: [&str; 6] = [
    "https://api.openai.com/v1",
    "https://api.anthropic.com/v1",
    "https://generativelanguage.googleapis.com/v1beta/openai",
    "https://api.groq.com/openai/v1",
    "https://api.mistral.ai/v1",
    "https://api.together.ai/v1",
];

/// The name of the hosted service at this address. `None` for an address that Eva does not know.
pub fn service_name(base_url: &str) -> Option<&'static str> {
    Some(match base_url.trim().trim_end_matches('/') {
        "https://openrouter.ai/api/v1" => "OpenRouter",
        "https://api.deepseek.com/v1" | "https://api.deepseek.com" => "DeepSeek",
        "https://api.x.ai/v1" => "xAI",
        "https://api.openai.com/v1" => "OpenAI",
        "https://api.anthropic.com/v1" => "Anthropic",
        "https://generativelanguage.googleapis.com/v1beta/openai" => "Google Gemini",
        "https://api.groq.com/openai/v1" => "Groq",
        "https://api.mistral.ai/v1" => "Mistral",
        "https://api.together.ai/v1" => "Together",
        _ => return None,
    })
}

/// Whether this is a person's own server and not a hosted service that Eva knows. Only the server
/// itself can say which levels it takes.
pub fn is_own_server(base_url: &str) -> bool {
    openai_effort_levels(base_url).is_empty() && !AUTOMATIC_ONLY.contains(&base_url.trim().trim_end_matches('/'))
}

/// The levels a saved account at this address can be given. Eva cannot know what a person's own
/// server takes, so there every level is open.
pub fn account_effort_levels(base_url: &str) -> &'static [&'static str] {
    if is_own_server(base_url) { &EFFORT_LEVELS } else { openai_effort_levels(base_url) }
}

/// The wanted level, or the nearest weaker one in `levels`. A level below them all becomes the
/// weakest. Empty when nothing was asked for or the model takes no level.
pub fn clamp_effort(levels: &[&'static str], wanted: &str) -> &'static str {
    let wanted = wanted.trim().to_ascii_lowercase();
    let Some(rank) = EFFORT_LEVELS.iter().position(|level| *level == wanted) else {
        return "";
    };
    let reachable = |level: &&&'static str| EFFORT_LEVELS[..=rank].contains(*level);
    levels.iter().rev().find(reachable).or(levels.first()).copied().unwrap_or("")
}

/// The level just below `level` in `levels`, or empty when it is the weakest.
pub fn weaker_effort(levels: &[&'static str], level: &str) -> &'static str {
    levels.iter().take_while(|known| **known != level).last().copied().unwrap_or("")
}

/// The value for `reasoning_effort`, or `None` to leave the field out: `auto` and `default` both
/// mean the model's own level. An endpoint without a
/// known list gets the level its owner wrote in the configuration, unchanged.
pub fn openai_effort(base_url: &str, wanted: &str) -> Option<String> {
    let wanted = wanted.trim();
    if matches!(wanted, "" | "auto" | "default") {
        return None;
    }
    let levels = openai_effort_levels(base_url);
    let known = clamp_effort(levels, wanted);
    Some(if known.is_empty() { wanted.to_string() } else { known.to_string() })
}

/// The name people read for a level.
pub fn effort_name(level: &str) -> &str {
    match level {
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra high",
        "max" => "Max",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_models_offer_only_the_levels_they_accept() {
        let xhigh: &[&str] = &["low", "medium", "high", "xhigh"];
        for model in ["gemini-4-neon", "google/gemini-4-hydrogen", "gemini-helium", "GEMINI-4-NEON"] {
            assert_eq!(gemini_effort_levels(model), xhigh, "{model}");
        }
        for model in ["gemini-4-argon", "gemini-4-carbon", "gemini-3.8-flash", "gemini-future"] {
            assert_eq!(gemini_effort_levels(model), ["low", "medium", "high"], "{model}");
        }
        assert_eq!(gemini_effort_levels("gemini-3-pro-preview"), ["low", "high"]);
        assert!(gemini_effort_levels("gemini-2.5-flash").is_empty());
        assert_eq!(gemini_own_level("google/Gemini-4-Neon"), "high");
        assert_eq!(gemini_own_level("gemini-4-argon"), "", "nothing is claimed about the others");
    }

    #[test]
    fn an_unsupported_level_becomes_the_nearest_weaker_one() {
        let neon = gemini_effort_levels("gemini-4-neon");
        assert_eq!(clamp_effort(neon, "xhigh"), "xhigh");
        assert_eq!(clamp_effort(neon, "max"), "xhigh");
        assert_eq!(clamp_effort(gemini_effort_levels("gemini-4-argon"), "max"), "high");
        assert_eq!(clamp_effort(&["low", "high"], "medium"), "low");
        assert_eq!(clamp_effort(&["high", "max"], "low"), "high");
        assert_eq!(clamp_effort(neon, ""), "");
        assert_eq!(clamp_effort(neon, "ultra"), "");
        assert_eq!(clamp_effort(&[], "high"), "");
        assert_eq!(weaker_effort(neon, "xhigh"), "high");
        assert_eq!(weaker_effort(&["low", "high"], "high"), "low");
        assert_eq!(weaker_effort(neon, "low"), "");
    }

    #[test]
    fn openai_effort_follows_the_endpoint() {
        assert_eq!(openai_effort("https://api.x.ai/v1/", "max").as_deref(), Some("xhigh"));
        assert_eq!(openai_effort("https://openrouter.ai/api/v1", "max").as_deref(), Some("max"));
        assert_eq!(openai_effort("https://openrouter.ai/api/v1", ""), None);
        assert_eq!(openai_effort("http://127.0.0.1:8080/v1", "auto"), None);
        assert_eq!(openai_effort("http://127.0.0.1:8080/v1", "default"), None);
        // Written by the owner for a server Eva knows nothing about.
        assert_eq!(openai_effort("http://127.0.0.1:8080/v1", "high").as_deref(), Some("high"));
        assert!(openai_effort_levels("http://127.0.0.1:8080/v1").is_empty());
        assert!(openai_effort_levels("https://api.openai.com/v1").is_empty());
    }

    #[test]
    fn an_account_takes_the_levels_of_its_service() {
        assert_eq!(account_effort_levels("https://api.deepseek.com"), ["low", "high", "max"]);
        assert_eq!(account_effort_levels("https://api.x.ai/v1/"), ["low", "medium", "high", "xhigh"]);
        assert_eq!(account_effort_levels("https://openrouter.ai/api/v1"), EFFORT_LEVELS);
        assert_eq!(account_effort_levels("http://127.0.0.1:8080/v1"), EFFORT_LEVELS);
        for service in AUTOMATIC_ONLY {
            assert!(account_effort_levels(service).is_empty(), "{service}");
            assert!(!is_own_server(service), "{service}");
        }
    }
}

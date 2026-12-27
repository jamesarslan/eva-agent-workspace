//! Public list prices for hosted models, used both for API-key billing and for showing what a turn
//! inside a plan is worth.
//!
//! Prices are in US dollars per million tokens. A newer list loaded from a service (such as
//! OpenRouter's public `/models` list) replaces the built-in table. A model whose price is not
//! known returns `None` — never `0`.

use eva_router::{Lane, LaneKind};
use serde::{Deserialize, Serialize};

use crate::facts::{find_catalog_facts, model_facts, runs_nearby};

pub const OPENROUTER_URL: &str = "https://openrouter.ai/api/v1";

pub(crate) use eva_endpoints::is_canonical_openrouter;

/// Whether `model` is an explicit OpenRouter `:nitro` priority routing variant.
///
/// OpenRouter only lists base model IDs; `:nitro` shares the base model's abilities, but priority
/// routing may cost more than the base list price and is never free or fixed-base-priced.
pub(crate) fn is_openrouter_nitro_model(model: &str) -> bool {
    let Some((base, suffix)) = model.trim().rsplit_once(':') else {
        return false;
    };
    !base.is_empty() && suffix.eq_ignore_ascii_case("nitro")
}

/// Date of the built-in fallback price table (`YYYY-MM-DD`).
pub const BUILTIN_PRICES_DATE: &str = "2026-12-26";
/// Unix timestamp (UTC) corresponding to [`BUILTIN_PRICES_DATE`].
pub const BUILTIN_PRICES_EPOCH: u64 = 1_798_243_200;

/// Public list price of one model, in US dollars per million tokens.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelPrice {
    pub input: f64,
    pub output: f64,
    /// Discounted price for prompt tokens read from cache, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    /// Price for prompt tokens written to cache, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<f64>,
}

impl ModelPrice {
    /// Construct a [`ModelPrice`]. A reused/cache-read rate of `0` beside a non-zero input price
    /// means "not known" (not free) and is normalized to `None`.
    pub const fn new(input: f64, output: f64, cache_read: Option<f64>, cache_write: Option<f64>) -> Self {
        let cache_read = match cache_read {
            Some(rate) if input > 0.0 && rate <= 0.0 => None,
            other => other,
        };
        Self { input, output, cache_read, cache_write }
    }

    /// Whether both input and output are free (`0.0`).
    pub fn is_free(&self) -> bool {
        self.input <= 0.0 && self.output <= 0.0
    }

    /// Compute US dollars for `read` (new prompt), `reused` (cached prompt), and `written` (output)
    /// tokens. Returns `(dollars, up_to)` where `up_to` is true when `reused > 0` but no cheaper
    /// cache-read rate is known.
    pub fn dollars(&self, read: u64, reused: u64, written: u64) -> (f64, bool) {
        let cached = self.cache_read.filter(|&rate| rate > 0.0 || self.input <= 0.0);
        let (prompt_dollars, up_to) = match cached {
            Some(cached_rate) => (read as f64 * self.input + reused as f64 * cached_rate, false),
            None => ((read + reused) as f64 * self.input, reused > 0),
        };
        let total = (prompt_dollars + written as f64 * self.output) / 1_000_000.0;
        (total, up_to)
    }

    /// Short plain-English rate for the model picker: `"$5 / $30 a million"`.
    pub fn per_million_words(&self) -> String {
        format!("{} / {} a million", dollar_rate(self.input), dollar_rate(self.output))
    }
}

/// Format a per-million USD rate cleanly: `$5`, `$1.25`, `$0.30`, `$0.05`.
pub fn dollar_rate(amount: f64) -> String {
    if !amount.is_finite() || amount < 0.0 {
        return "$0".into();
    }
    let rounded = amount.round();
    if (amount - rounded).abs() < 1e-6 {
        format!("${rounded:.0}")
    } else if (amount * 100.0 - (amount * 100.0).round()).abs() < 1e-4 {
        format!("${amount:.2}")
    } else {
        let text = format!("{amount:.3}");
        format!("${}", text.trim_end_matches('0').trim_end_matches('.'))
    }
}

struct BuiltinRow {
    id: &'static str,
    input: f64,
    output: f64,
    cache_read: Option<f64>,
    cache_write: Option<f64>,
}

const fn row(
    id: &'static str,
    input: f64,
    output: f64,
    cache_read: Option<f64>,
    cache_write: Option<f64>,
) -> BuiltinRow {
    let cache_read = match cache_read {
        Some(rate) if input > 0.0 && rate <= 0.0 => None,
        other => other,
    };
    BuiltinRow { id, input, output, cache_read, cache_write }
}

/// Curated table of public list prices (USD per million tokens), dated [`BUILTIN_PRICES_DATE`].
/// A newer list loaded from a service (such as OpenRouter) takes precedence over this table.
const BUILTIN: &[BuiltinRow] = &[
    // OpenAI GPT-5 and newer
    row("gpt-6.3-astra", 8.0, 40.0, Some(0.4), Some(10.0)),
    row("gpt-6.2-cyber", 40.0, 200.0, Some(2.0), Some(50.0)),
    row("gpt-6.2-astra-pro", 8.0, 40.0, Some(0.4), Some(10.0)),
    row("gpt-6.2-astra", 8.0, 40.0, Some(0.4), Some(10.0)),
    row("gpt-6.2-sol-pro", 2.0, 10.0, Some(0.1), Some(2.5)),
    row("gpt-6.2-sol", 2.0, 10.0, Some(0.1), Some(2.5)),
    row("gpt-6.1-terra-pro", 1.0, 5.0, Some(0.05), Some(1.25)),
    row("gpt-6.1-terra", 1.0, 5.0, Some(0.05), Some(1.25)),
    row("gpt-6.1-sol-pro", 2.0, 10.0, Some(0.1), Some(2.5)),
    row("gpt-6.1-sol", 2.0, 10.0, Some(0.1), Some(2.5)),
    row("gpt-6-astra-pro", 10.0, 50.0, Some(1.0), Some(12.5)),
    row("gpt-6-astra", 10.0, 50.0, Some(1.0), Some(12.5)),
    row("gpt-6-sol-pro", 2.0, 10.0, Some(0.2), Some(2.5)),
    row("gpt-6-sol", 2.0, 10.0, Some(0.2), Some(2.5)),
    row("gpt-6-luna-pro", 0.1, 0.5, Some(0.01), Some(0.125)),
    row("gpt-6-luna", 0.1, 0.5, Some(0.01), Some(0.125)),
    row("gpt-5.6-cyber", 12.5, 75.0, Some(1.25), Some(15.625)),
    row("gpt-5.6-sol-pro", 5.0, 30.0, Some(0.5), Some(6.25)),
    row("gpt-5.6-sol", 5.5, 33.0, Some(0.55), Some(6.875)),
    row("gpt-5.6-terra-pro", 2.0, 12.0, Some(0.2), Some(2.5)),
    row("gpt-5.6-terra", 2.0, 12.0, Some(0.2), Some(2.5)),
    row("gpt-5.6-luna-pro", 0.2, 1.2, Some(0.02), Some(0.25)),
    row("gpt-5.6-luna", 0.2, 1.2, Some(0.02), Some(0.25)),
    row("gpt-5.5-pro", 30.0, 180.0, None, None),
    row("gpt-5.5", 5.0, 30.0, Some(0.5), None),
    row("gpt-5.4-pro", 30.0, 180.0, None, None),
    row("gpt-5.4-mini", 0.75, 4.5, Some(0.075), None),
    row("gpt-5.4-nano", 0.2, 1.25, Some(0.02), None),
    row("gpt-5.4", 2.5, 15.0, Some(0.25), None),
    row("gpt-5.3-codex", 1.75, 14.0, Some(0.175), None),
    row("gpt-5.2-pro", 21.0, 168.0, None, None),
    row("gpt-5.2-codex", 1.75, 14.0, Some(0.175), None),
    row("gpt-5.2-chat", 1.75, 14.0, Some(0.175), None),
    row("gpt-5.2", 1.75, 14.0, Some(0.175), None),
    row("gpt-5.1-codex-max", 1.25, 10.0, Some(0.125), None),
    row("gpt-5.1-codex-mini", 0.25, 2.0, Some(0.03), None),
    row("gpt-5.1-codex", 1.25, 10.0, Some(0.13), None),
    row("gpt-5.1", 1.25, 10.0, Some(0.125), None),
    row("gpt-5-mini", 0.25, 2.0, Some(0.03), None),
    row("gpt-5-nano", 0.05, 0.4, Some(0.01), None),
    row("gpt-5", 1.25, 10.0, Some(0.125), None),
    // Anthropic Claude 4.5 and newer
    row("claude-opus-5.6", 4.0, 20.0, Some(0.2), Some(5.0)),
    row("claude-sonnet-5.6", 2.0, 10.0, Some(0.1), Some(2.5)),
    row("claude-opus-5.5", 4.0, 20.0, Some(0.2), Some(5.0)),
    row("claude-sonnet-5.5", 2.0, 10.0, Some(0.1), Some(2.5)),
    row("claude-haiku-5.5", 0.1, 0.5, Some(0.01), Some(0.125)),
    row("claude-fable-5.2", 8.0, 40.0, Some(0.2), Some(10.0)),
    row("claude-mythos-5.2", 8.0, 40.0, Some(0.2), Some(10.0)),
    row("claude-fable-5.1", 10.0, 50.0, Some(0.25), Some(12.5)),
    row("claude-mythos-5.1", 10.0, 50.0, Some(0.25), Some(12.5)),
    row("claude-opus-5", 5.0, 25.0, Some(0.5), Some(6.25)),
    row("claude-sonnet-5", 2.0, 10.0, Some(0.2), Some(2.5)),
    row("claude-fable-5", 10.0, 50.0, Some(1.0), Some(12.5)),
    row("claude-mythos-5", 10.0, 50.0, Some(1.0), Some(12.5)),
    row("claude-opus-4.8", 5.0, 25.0, Some(0.5), Some(6.25)),
    row("claude-opus-4.7", 5.0, 25.0, Some(0.5), Some(6.25)),
    row("claude-opus-4.6", 5.0, 25.0, Some(0.5), Some(6.25)),
    row("claude-sonnet-4.6", 3.0, 15.0, Some(0.3), Some(3.75)),
    row("claude-opus-4.5", 5.0, 25.0, Some(0.5), Some(6.25)),
    row("claude-sonnet-4.5", 3.0, 15.0, Some(0.3), Some(3.75)),
    row("claude-haiku-4.5", 1.0, 5.0, Some(0.1), Some(1.25)),
    // Google Gemini 2.5 and newer
    row("gemini-4-carbon", 4.0, 20.0, Some(0.2), None),
    row("gemini-4-argon", 4.0, 20.0, Some(0.2), None),
    row("gemini-4-neon", 3.0, 15.0, Some(0.15), None),
    row("gemini-4-hydrogen", 1.5, 7.5, Some(0.075), None),
    row("gemini-helium", 1.5, 7.5, Some(0.075), None),
    row("gemini-3.8-flash", 0.825, 4.125, Some(0.0825), Some(0.0417)),
    row("gemini-3.7-flash", 0.75, 3.75, Some(0.075), Some(0.0417)),
    row("gemini-3.6-flash", 0.75, 3.75, Some(0.075), Some(0.0417)),
    row("gemini-3.5-flash", 1.5, 9.0, Some(0.15), Some(0.0833)),
    row("gemini-3.5-flash-lite", 0.3, 2.5, Some(0.03), Some(0.0833)),
    row("gemini-3.1-pro", 2.0, 12.0, Some(0.2), Some(0.375)),
    row("gemini-3.1-flash-lite", 0.25, 1.5, Some(0.025), Some(0.0833)),
    row("gemini-3-flash", 0.5, 3.0, Some(0.05), Some(0.0833)),
    row("gemini-2.5-pro", 1.25, 10.0, Some(0.125), Some(0.375)),
    row("gemini-2.5-flash-lite", 0.1, 0.4, Some(0.01), Some(0.0833)),
    // xAI Grok 4 and newer
    row("grok-4.7", 2.0, 6.0, Some(0.5), None),
    row("grok-4.6", 2.0, 6.0, Some(0.5), None),
    row("grok-4.5", 2.0, 6.0, Some(0.3), None),
    row("grok-4.3", 1.25, 2.5, Some(0.2), None),
    row("grok-4.20-multi-agent", 1.25, 2.5, Some(0.2), None),
    row("grok-4.20", 1.25, 2.5, Some(0.2), None),
    // Moonshot Kimi K2.5 and newer
    row("kimi-k3.2-flash", 0.3, 1.2, Some(0.006), None),
    row("kimi-k3.1-pro", 0.3, 8.0, Some(0.15), None),
    row("kimi-k3", 0.192, 15.9, Some(0.182), None),
    row("kimi-k2.7-code", 0.63, 3.5, Some(0.15), None),
    row("kimi-k2.6", 0.65, 3.41, Some(0.15), None),
    row("kimi-k2.5", 0.6, 3.0, Some(0.1), None),
    // Z.AI GLM 4.6 and newer
    row("glm-5.4", 1.4, 4.4, Some(0.26), None),
    row("glm-5.3-prime", 1.68, 5.28, Some(0.336), None),
    row("glm-5.3-flashx", 0.37, 1.25, Some(0.075), None),
    row("glm-5.3-flash", 0.075, 0.25, Some(0.015), None),
    row("glm-5.3", 0.45, 2.0, None, None),
    row("glm-5.2", 0.62, 2.42, Some(0.14), None),
    row("glm-5.1", 0.966, 3.036, Some(0.1794), None),
    row("glm-5v-turbo", 1.2, 4.0, Some(0.24), None),
    row("glm-5", 0.6, 1.92, Some(0.12), None),
    row("glm-4.7-flash", 0.0605, 0.4, None, None),
    row("glm-4.7", 0.4, 1.75, Some(0.08), None),
    row("glm-4.6v", 0.3, 0.9, Some(0.05), None),
    row("glm-4.6", 0.5, 2.0, Some(0.1), None),
    // DeepSeek
    row("deepseek-v4.1-flash", 0.05, 0.24, Some(0.018), None),
    row("deepseek-v4-pro", 0.89, 1.5069, Some(0.2), None),
    row("deepseek-v4-flash", 0.09, 0.18, Some(0.018), None),
    row("deepseek-v3.2", 0.26, 0.38, Some(0.13), None),
    row("deepseek-v3.2-exp", 0.27, 0.41, None, None),
    row("deepseek-v3.1-terminus", 0.27, 1.0, None, None),
    row("deepseek-chat-v3.1", 0.25, 0.95, Some(0.13), None),
    row("deepseek-r1-0528", 0.5, 2.15, Some(0.35), None),
    row("deepseek-chat", 0.2574, 1.0287, None, None),
    // MiniMax M2.5 and newer
    row("minimax-m4", 0.8, 3.1, Some(0.05), None),
    row("minimax-m3.1-flash", 0.15, 0.6, Some(0.015), None),
    row("minimax-m3", 0.3, 1.2, Some(0.06), None),
    row("minimax-m2.7", 0.6, 1.8, None, None),
    row("minimax-m2.5", 0.3, 1.2, Some(0.06), None),
];

/// Normalize a model name for matching across providers (strips vendor prefix like `openai/`,
/// OpenRouter `:variant` suffix, `-preview` / `-latest`, and trailing 8-digit date stamps).
pub(crate) fn canonical_model_key(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let without_vendor = trimmed.rsplit_once('/').map_or(trimmed.as_str(), |(_, rest)| rest);
    let without_variant = without_vendor.split_once(':').map_or(without_vendor, |(head, _)| head);
    let mut s = without_variant.to_string();
    // Strip trailing -YYYYMMDD or -YYYY-MM-DD date suffix.
    if let Some((head, tail)) = s.rsplit_once('-') {
        if tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_digit()) {
            s = head.to_string();
        }
    }
    if s.len() > 11 {
        let tail = &s[s.len() - 11..];
        let b = tail.as_bytes();
        if b[0] == b'-'
            && b[5] == b'-'
            && b[8] == b'-'
            && [1, 2, 3, 4, 6, 7, 9, 10].into_iter().all(|i| b[i].is_ascii_digit())
        {
            s.truncate(s.len() - 11);
        }
    }
    for suffix in ["-preview", "-latest"] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.to_string();
        }
    }
    s
}

/// Strip a trailing effort level suffix (`-low`, `-medium`, `-high`, `-xhigh`, `-max`, `-minimal`,
/// `-none`) when falling back from an exact model match.
pub(crate) fn strip_effort_suffix(key: &str) -> Option<&str> {
    for level in ["xhigh", "medium", "minimal", "high", "low", "max", "none"] {
        if let Some(head) = key.strip_suffix(level).and_then(|rest| rest.strip_suffix('-')) {
            if !head.is_empty() {
                return Some(head);
            }
        }
    }
    None
}

fn find_builtin(key: &str) -> Option<ModelPrice> {
    let key_dot = key.replace('-', ".");
    BUILTIN.iter().find_map(|entry| {
        let exact = entry.id == key || entry.id.replace('-', ".") == key_dot;
        exact.then_some(ModelPrice::new(entry.input, entry.output, entry.cache_read, entry.cache_write))
    })
}

/// Look up a model in the built-in table (matching `-` and `.` version separators interchangeably,
/// stripping vendor/program prefixes and optional trailing effort levels).
pub fn builtin_price(model: &str) -> Option<ModelPrice> {
    let key = canonical_model_key(model);
    if key.is_empty() {
        return None;
    }
    find_builtin(&key).or_else(|| strip_effort_suffix(&key).and_then(find_builtin))
}

/// Look up the public list price for `model` at an optional `service_url`.
///
/// Order of precedence:
/// 1. Explicit pricing reported by `service_url` in `model-facts.json`.
/// 2. OpenRouter's public `/models` list in `model-facts.json`, when newer than
///    [`BUILTIN_PRICES_EPOCH`] (so a fresh list replaces the built-in table).
/// 3. The built-in table ([`BUILTIN_PRICES_DATE`]).
/// 4. Older OpenRouter facts for models not in the built-in table.
/// 5. `None` when unknown — never `0`.
pub fn lookup_price(service_url: Option<&str>, model: &str) -> Option<ModelPrice> {
    lookup_price_with_catalog(OPENROUTER_URL, service_url, model)
}

pub(crate) fn lookup_price_with_catalog(
    catalog_url: &str,
    service_url: Option<&str>,
    model: &str,
) -> Option<ModelPrice> {
    let model = model.trim();
    if model.is_empty() {
        return None;
    }
    if service_url.is_some_and(is_canonical_openrouter) && is_openrouter_nitro_model(model) {
        return None;
    }
    if let Some(url) = service_url.filter(|u| !u.trim().is_empty()) {
        if let Some(facts) = model_facts(url, model) {
            if let (Some(input), Some(output)) = (facts.input_price, facts.output_price) {
                return Some(ModelPrice::new(input, output, facts.cache_read_price, facts.cache_write_price));
            }
        }
    }
    let openrouter = find_catalog_facts(catalog_url, model).and_then(|(listed_at, facts)| {
        Some((listed_at, ModelPrice::new(facts.input_price?, facts.output_price?, facts.cache_read_price, facts.cache_write_price)))
    });
    if let Some((listed_at, price)) = openrouter {
        if listed_at >= BUILTIN_PRICES_EPOCH {
            return Some(price);
        }
        return builtin_price(model).or(Some(price));
    }
    builtin_price(model)
}

/// Public list price for the model behind `lane` (works for paid API keys, Vertex, and plans like
/// Codex/ChatGPT/CLI). Returns `None` for local/nearby servers or unknown models.
pub fn lane_model_price(lane: &Lane) -> Option<ModelPrice> {
    if runs_nearby(lane) {
        return None;
    }
    match &lane.kind {
        LaneKind::OpenAi { model, .. } => lookup_price(Some(lane.kind.service_url()), model),
        LaneKind::Codex { model, .. } | LaneKind::ChatGpt { model, .. } => lookup_price(None, model),
        LaneKind::Vertex { model, .. } => lookup_price(None, model),
        LaneKind::Cli { .. } => lookup_price(None, &lane.label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::learn_facts;
    use eva_endpoints::ModelFacts;

    #[test]
    fn reused_tokens_are_cheaper_when_cache_price_is_known() {
        let price = builtin_price("claude-sonnet-4-6").expect("claude sonnet priced");
        assert_eq!(price.cache_read, Some(0.30));
        // 10k new + 90k reused + 2k written:
        // new: 10k * $3 / 1M = $0.03
        // reused: 90k * $0.30 / 1M = $0.027
        // written: 2k * $15 / 1M = $0.03
        // total = $0.087 (vs $0.33 without cache discount!)
        let (dollars, up_to) = price.dollars(10_000, 90_000, 2_000);
        assert!(!up_to);
        assert!((dollars - 0.087).abs() < 1e-9, "got {dollars}");

        // Without cache_read price, reused tokens mark up_to = true.
        let flat = ModelPrice::new(3.0, 15.0, None, None);
        let (upper, is_up_to) = flat.dollars(10_000, 90_000, 2_000);
        assert!(is_up_to);
        assert!((upper - 0.33).abs() < 1e-9, "got {upper}");
    }

    #[test]
    fn unknown_model_returns_none_never_zero() {
        assert_eq!(lookup_price(None, "mystery-private-model-9000"), None);
        assert_eq!(lookup_price(Some("https://silent.example.com/v1"), "unknown-demo"), None);
    }

    #[test]
    fn dated_prefixed_and_effort_suffixed_names_match_builtin_table() {
        assert_eq!(builtin_price("anthropic/claude-sonnet-4.6-20260201"), builtin_price("claude-sonnet-4-6"));
        assert_eq!(builtin_price("openai/gpt-5.4-2026-03-01"), builtin_price("gpt-5.4"));
        assert_eq!(builtin_price("google/gemini-2.5-pro-preview"), builtin_price("gemini-2.5-pro"));
        assert_eq!(builtin_price("x-ai/grok-4.7"), builtin_price("grok-4.7"));
        assert_eq!(builtin_price("moonshotai/kimi-k3"), builtin_price("kimi-k3"));
        assert_eq!(builtin_price("z-ai/glm-5.4"), builtin_price("glm-5.4"));
        // Trailing effort levels and program prefixes resolve cleanly.
        assert_eq!(builtin_price("gemini-4-carbon-medium"), builtin_price("gemini-4-carbon"));
        assert_eq!(builtin_price("claude-opus-5-5-high"), builtin_price("claude-opus-5.5"));
        assert_eq!(builtin_price("claude/claude-opus-5-6"), builtin_price("claude-opus-5.6"));
        assert_eq!(builtin_price("gpt-6.3-astra").unwrap().input, 8.0);
        assert_eq!(builtin_price("gpt-5.1-codex-max").unwrap().input, 1.25);
        // Unnumbered aliases have no price of their own.
        assert_eq!(builtin_price("opus"), None);
        assert_eq!(builtin_price("sonnet"), None);
        assert_eq!(builtin_price("Gemini Carbon"), None);
        // Reused price of 0 beside a normal input price means "not known", NOT free.
        let glm53 = builtin_price("glm-5.3").expect("glm-5.3 priced");
        assert_eq!(glm53.cache_read, None);
        let (_, up_to) = glm53.dollars(1_000, 5_000, 500);
        assert!(up_to);
        let zero_cached = ModelPrice::new(1.0, 4.0, Some(0.0), None);
        assert_eq!(zero_cached.cache_read, None);
        assert!(zero_cached.dollars(0, 1_000, 0).1);
    }

    #[test]
    fn newer_openrouter_list_replaces_builtin_price() {
        let catalog = "https://catalog-price-test.example.com/v1";
        let model = "gpt-5.4-mini";
        let before = builtin_price(model).unwrap();
        learn_facts(
            catalog,
            vec![(
                "openai/gpt-5.4-mini".into(),
                ModelFacts {
                    input_price: Some(0.88),
                    output_price: Some(5.55),
                    cache_read_price: Some(0.09),
                    ..Default::default()
                },
            )],
        );
        let after = lookup_price_with_catalog(catalog, None, model).unwrap();
        assert_ne!(after.input, before.input);
        assert!((after.input - 0.88).abs() < 1e-9);
        assert!((after.output - 5.55).abs() < 1e-9);
        assert_eq!(after.cache_read, Some(0.09));
    }

    #[test]
    fn format_per_million_uses_plain_clean_numbers() {
        assert_eq!(ModelPrice::new(5.0, 30.0, None, None).per_million_words(), "$5 / $30 a million");
        assert_eq!(ModelPrice::new(1.25, 10.0, None, None).per_million_words(), "$1.25 / $10 a million");
        assert_eq!(ModelPrice::new(0.30, 2.50, None, None).per_million_words(), "$0.30 / $2.50 a million");
    }

    #[test]
    fn openrouter_nitro_never_uses_fixed_base_prices_and_leaves_other_endpoints_alone() {
        let builtin_base = "deepseek/deepseek-v4.1-flash";
        let builtin_nitro = "deepseek/deepseek-v4.1-flash:nitro";
        assert!(builtin_price(builtin_base).is_some());

        // Canonical OpenRouter suppresses fixed base/builtin pricing for :nitro.
        for canonical in [
            "https://openrouter.ai/api/v1",
            "https://openrouter.ai/api/v1/",
            "https://OPENROUTER.AI/api/v1",
        ] {
            assert_eq!(lookup_price(Some(canonical), builtin_nitro), None, "{canonical}");
            assert_eq!(lookup_price(Some(canonical), "deepseek/deepseek-v4.1-flash:NITRO"), None, "{canonical}");
            assert_eq!(lookup_price(Some(canonical), ":nitro"), None, "{canonical}");
        }
        // Base model on canonical OpenRouter keeps its price.
        assert!(lookup_price(Some(OPENROUTER_URL), builtin_base).is_some());

        // Non-canonical and custom endpoints are unaffected.
        for other in [
            "https://custom.example.com/v1",
            "http://openrouter.ai/api/v1",
            "https://sub.openrouter.ai/api/v1",
            "https://openrouter.ai.example.com/api/v1",
            "https://openrouter.ai/other/v1",
            "https://user@openrouter.ai/api/v1",
            "https://openrouter.ai/api/v1?x=1",
        ] {
            assert!(!is_canonical_openrouter(other), "{other}");
            assert!(lookup_price(Some(other), builtin_nitro).is_some(), "should not alter non-canonical {other}");
        }
    }
}

//! How much text Eva keeps in front of a model, decided in one place for the command line, Chat,
//! Work and routines.
//!
//! The person's own setting comes first. Without one Eva takes the window a server on this
//! computer has loaded, then a limit it learned from a refused request, then what the service says
//! in its list of models or a fact Eva ships for the vendor's own model. Only when nobody says
//! anything it goes by the kind of model, or makes a careful guess. Two numbers are never used: the
//! window a model on a person's own server was trained with, because a server is often started with
//! less, and the default the router gives a kind of lane, because it says nothing about the model.

use std::fmt;

use eva_harness::{ContextBudget, DEFAULT_WINDOW_TOKENS};
use eva_router::{Lane, LaneKind};
use serde::{Deserialize, Serialize};

use crate::context_store::{is_relay, without_secrets, ContextWindowStore, Place};
use crate::effort::on_own_server;
use crate::facts::{at_service, model_facts, usual_context};
use crate::plan;
use crate::LaneModelOptions;

/// The most Eva uses on its own, except for a model with one price for every length, which gets all
/// it holds. A person can set another size.
///
/// What a long task needs: a step adds about 3,000 tokens for the call and its result. Old text is
/// shortened from 80% of the window at the latest, here 160,000, so a turn runs through some 50
/// steps without losing what it read. A longer one goes on with older text shortened.
///
/// What it costs: every step sends the whole conversation again. Several Gemini models charge
/// twice the price for all of a request above 200,000 tokens, and 160,000 stays well below that.
/// A local server also needs minutes to read a prompt of this size for the first time.
pub const AUTOMATIC_LIMIT: usize = 200_000;

/// The smallest window Eva can work with.
pub(crate) const SMALLEST: usize = 2_048;

/// Sizes a person can set.
const SETTABLE: std::ops::RangeInclusive<usize> = SMALLEST..=1_048_576;

/// A Gemini model that is not on Eva's list, such as one that came out after this version of
/// Eva. Before the list, Eva used this size for all of them.
const UNLISTED_GEMINI: usize = 65_536;

/// A model of a service that says nothing about it. Its models of today hold this much or more, and
/// one that holds less names its limit when it refuses a request.
const UNLISTED_AT_SERVICE: usize = 65_536;

/// Working context Eva starts from for a person's own server when it says nothing about its
/// loaded size. Large enough for ordinary work without early compaction; a smaller server lowers
/// on its first refusal and is remembered.
pub(crate) const OWN_SERVER_ASSUMED: usize = 32_768;

/// Plain one-line notice shown when a person's own server does not report its context window.
pub const OWN_SERVER_ASSUMED_NOTICE: &str =
    "This server did not say how much it holds. Eva will start with 32,768 tokens.";

/// What the Gemini models listed in `eva-model-vertex` hold.
const GEMINI_WINDOW: usize = 1_048_576;

/// Where the number came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowSource {
    /// A person set it.
    Setting,
    /// The server on this computer has this much loaded.
    Server,
    /// The model refused a longer request before.
    Learned,
    /// Eva ships it for this model.
    Known,
    /// The service says it in its list of models.
    Listed,
    /// Models of this kind usually hold this much.
    Usual,
    /// The model holds more than Eva uses on its own.
    Limit,
    /// Nothing is known.
    Assumed,
}

/// The working context of a model in tokens, and how Eva knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub tokens: usize,
    pub source: WindowSource,
}

impl fmt::Display for Window {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let why = match self.source {
            WindowSource::Setting => "as set for this model",
            WindowSource::Assumed => "a careful guess, because Eva does not know how much this model holds",
            WindowSource::Server => "as the server reports",
            WindowSource::Learned => "learned from a request the model refused",
            WindowSource::Known => "known for this model",
            WindowSource::Listed => "as its service lists it",
            WindowSource::Usual => "a guess from the kind of model, because its service does not say how much it holds",
            WindowSource::Limit => "the most Eva uses unless you set more",
        };
        write!(f, "{} tokens, {why}", with_commas(self.tokens))
    }
}

fn with_commas(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Everything that can say how large the window is.
struct Evidence {
    setting: Option<usize>,
    server: Option<usize>,
    learned: Option<usize>,
    /// Saved by an older Eva under the lane alone. It may be about a model that is long gone.
    learned_by_lane: Option<usize>,
    known: Option<usize>,
    listed: Option<usize>,
    usual: Option<usize>,
    assumed: usize,
    /// The most Eva uses of this model on its own.
    most: usize,
}

fn decide(evidence: &Evidence) -> Window {
    let found = |tokens: Option<usize>, source| tokens.map(|tokens| Window { tokens, source });
    let server = found(evidence.server, WindowSource::Server);
    let learned = found(evidence.learned, WindowSource::Learned);
    let listed = found(evidence.listed, WindowSource::Listed);
    let smaller = |a: Window, b: Option<Window>| b.filter(|b| b.tokens < a.tokens).unwrap_or(a);
    if let Some(setting) = found(evidence.setting, WindowSource::Setting) {
        // A setting cannot make a server hold more than it does.
        return smaller(setting, server.or(learned).or(listed));
    }
    match server.or(learned).or(found(evidence.known, WindowSource::Known)).or(listed) {
        Some(window) if window.tokens > evidence.most => Window { tokens: evidence.most, source: WindowSource::Limit },
        Some(window) => window,
        None => {
            let usual = found(evidence.usual.map(|tokens| tokens.min(evidence.most)), WindowSource::Usual);
            let guess = usual.unwrap_or(Window { tokens: evidence.assumed, source: WindowSource::Assumed });
            smaller(guess, found(evidence.learned_by_lane, WindowSource::Learned))
        }
    }
}

impl WindowSource {
    /// Whether the number could just as well be another one.
    pub fn is_guess(self) -> bool {
        matches!(self, WindowSource::Usual | WindowSource::Assumed)
    }
}

/// The window Eva ships for a model at Google's own address, and the one Codex gives to every model
/// of a ChatGPT plan. OpenAI's own list for a plan comes before that.
fn known(lane: &Lane, model: &str) -> Option<usize> {
    match lane.kind {
        LaneKind::Vertex { .. } => eva_model_vertex::is_listed(model).then_some(GEMINI_WINDOW),
        LaneKind::Codex { .. } => Some(eva_model_codex::WINDOW_TOKENS as usize),
        LaneKind::ChatGpt { ref account, .. } => {
            let listed = model_facts(&plan::place(account), model).and_then(|facts| facts.context);
            Some(listed.map_or(eva_model_codex::WINDOW_TOKENS as usize, |tokens| tokens as usize).max(SMALLEST))
        }
        _ => None,
    }
}

/// How much of its window a model gets when nobody set a size.
fn most(lane: &Lane, model: &str) -> usize {
    match lane.kind {
        LaneKind::Vertex { .. } if !eva_model_vertex::costs_more_when_long(model) => GEMINI_WINDOW,
        _ => AUTOMATIC_LIMIT,
    }
}

/// The address of a server that may be asked: one that needs no key. Behind Eva's own relay this
/// is the server the relay leads to. Whether it is on this computer is checked before asking.
pub(crate) fn may_ask(lane: &Lane) -> Option<&str> {
    match &lane.kind {
        LaneKind::OpenAi { api_key, .. } if api_key.trim().is_empty() => Some(lane.kind.service_url()),
        _ => None,
    }
}

/// Whether `lane` points at a person's own OpenAI-compatible server rather than a hosted service.
pub(crate) fn is_own_openai_server(lane: &Lane) -> bool {
    !at_service(lane) && on_own_server(lane)
}

/// A server of the person's own that needs a key, and that key. The messages go straight there with
/// it. Behind Eva's relay only the relay has the account, and a service is not asked in this way.
fn own_with_key(lane: &Lane) -> Option<(&str, &str)> {
    match &lane.kind {
        LaneKind::OpenAi { base_url, api_key, service, .. } => {
            let direct = service.trim().is_empty() && !is_relay(&without_secrets(base_url));
            (direct && !api_key.trim().is_empty() && !at_service(lane)).then_some((base_url.as_str(), api_key.trim()))
        }
        _ => None,
    }
}

impl LaneModelOptions {
    fn setting_for(&self, lane: &Lane) -> Option<usize> {
        let (id, size) = self.context_window.as_ref()?;
        (id == &lane.id && SETTABLE.contains(size)).then_some(*size)
    }

    /// Tokens a request on this lane allows for thinking and the answer.
    pub(crate) fn answer_tokens(&self, lane: &Lane) -> usize {
        let answer = lane.effective_max_tokens(self.default_answer_budget);
        answer.saturating_add(lane.limits.thinking_headroom_tokens) as usize
    }

    /// The working context of `model` on `lane`. A `baseline` other than the default is the
    /// caller's own choice and counts as a setting.
    pub fn context_for(
        &self,
        lane: &Lane,
        model: &str,
        baseline: &ContextBudget,
        store: &ContextWindowStore,
    ) -> Context {
        let given = self.setting_for(lane).is_none() && baseline != &ContextBudget::default();
        let setting = if given { Some(baseline.window_tokens) } else { self.setting_for(lane) };
        let place = Place::new(lane, self.vertex_base_url.as_deref(), model, setting);
        let service = at_service(lane).then(|| lane.kind.service_url());
        let listed = service.and_then(|address| model_facts(address, model)?.context);
        let window = decide(&Evidence {
            setting,
            server: match own_with_key(lane) {
                Some((address, key)) => store.ask_with_key(address, key, model),
                None => may_ask(lane).and_then(|address| store.ask(address, model)),
            },
            learned: store.learned(&place),
            learned_by_lane: store.learned_by_lane(&lane.id),
            // Another address may be a proxy with a smaller limit.
            known: known(lane, model).filter(|_| self.vertex_base_url.is_none()),
            listed: listed.map(|tokens| tokens as usize).filter(|tokens| *tokens >= SMALLEST),
            usual: service.and_then(|_| usual_context(model)),
            assumed: match lane.kind {
                LaneKind::Vertex { .. } => UNLISTED_GEMINI,
                _ if service.is_some() => UNLISTED_AT_SERVICE,
                _ if is_own_openai_server(lane) => OWN_SERVER_ASSUMED,
                _ => DEFAULT_WINDOW_TOKENS,
            },
            most: most(lane, model),
        });
        let budget = if window.tokens == baseline.window_tokens && (given || window.source.is_guess()) {
            baseline.clone()
        } else {
            let answer = if given { baseline.reserve_for_reply } else { self.answer_tokens(lane).max(1024) };
            // Do not turn a large answer limit into a tiny space for the conversation.
            ContextBudget::new(window.tokens, answer.min(window.tokens / 4), baseline.compact_at_ratio)
        };
        Context { window, budget, place }
    }
}

/// What the harness needs to know about the window of one model.
#[derive(Debug, Clone, PartialEq)]
pub struct Context {
    pub window: Window,
    pub budget: ContextBudget,
    /// What a limit learned during the turn belongs to.
    pub place: Place,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context_store::WindowProbe;
    use std::sync::Arc;

    fn local() -> Lane {
        Lane {
            id: "small".into(),
            label: "Example".into(),
            enabled: true,
            kind: LaneKind::OpenAi {
                base_url: "http://127.0.0.1:8080".into(),
                model: "example".into(),
                api_key: String::new(),
                service: String::new(),
            },
            limits: Default::default(),
            purposes: Vec::new(),
            read_only: false,
        }
    }

    fn vertex(model: &str) -> Lane {
        let kind = LaneKind::Vertex {
            project_id: "demo".into(),
            location: "global".into(),
            model: model.into(),
            fast_model: String::new(),
            api_key: None,
            credentials_file: None,
        };
        Lane { id: "large".into(), kind, ..local() }
    }

    fn set(tokens: usize) -> LaneModelOptions {
        LaneModelOptions { context_window: Some(("small".into(), tokens)), ..Default::default() }
    }

    #[derive(Debug)]
    struct Loaded(usize);
    impl WindowProbe for Loaded {
        fn loaded(&self, address: &str, model: &str) -> Option<usize> {
            assert_eq!((address, model), ("http://127.0.0.1:8080", "example"));
            Some(self.0)
        }
        fn loaded_with_key(&self, address: &str, key: &str, model: &str) -> Option<usize> {
            assert_eq!(key, "secret");
            self.loaded(address, model)
        }
    }

    fn hosted(model: &str) -> Lane {
        let kind = LaneKind::OpenAi {
            base_url: "https://window.example.com/v1".into(),
            model: model.into(),
            api_key: "demo-key".into(),
            service: String::new(),
        };
        Lane { kind, ..local() }
    }

    #[test]
    fn the_list_of_a_service_decides_and_a_guess_says_that_it_is_one() {
        let auto = LaneModelOptions::default();
        let holds = |context| crate::ModelFacts { context: Some(context), ..Default::default() };
        crate::learn_facts("https://window.example.com/v1", vec![
            ("demo/listed".into(), holds(131_072)),
            ("demo/large".into(), holds(2_000_000)),
        ]);
        let of = |options: &LaneModelOptions, model: &str| window(options, &hosted(model), &silent());
        assert_eq!(of(&auto, "demo/listed"), (131_072, WindowSource::Listed));
        assert_eq!(of(&auto, "demo/listed:fast"), (131_072, WindowSource::Listed));
        assert_eq!(of(&auto, "demo/large"), (AUTOMATIC_LIMIT, WindowSource::Limit));
        assert_eq!(of(&set(262_144), "demo/listed"), (131_072, WindowSource::Listed));
        assert_eq!(of(&auto, "demo/qwen3-coder"), (AUTOMATIC_LIMIT, WindowSource::Usual));
        assert_eq!(of(&auto, "demo/unheard-of"), (65_536, WindowSource::Assumed));
        // What a refused request said about the model is closer than any list.
        let store = silent();
        store.record(&Place::new(&hosted("demo/listed"), None, "demo/listed", None), 100_000).unwrap();
        assert_eq!(window(&auto, &hosted("demo/listed"), &store), (100_000, WindowSource::Learned));
    }

    fn silent() -> ContextWindowStore {
        ContextWindowStore::in_memory()
    }

    fn server_with(tokens: usize) -> ContextWindowStore {
        silent().with_probe(Arc::new(Loaded(tokens)))
    }

    fn window(options: &LaneModelOptions, lane: &Lane, store: &ContextWindowStore) -> (usize, WindowSource) {
        let model = match &lane.kind {
            LaneKind::Vertex { model, .. } | LaneKind::OpenAi { model, .. } => model.clone(),
            LaneKind::Codex { .. } | LaneKind::ChatGpt { .. } | LaneKind::Cli { .. } => unreachable!(),
        };
        let w = options.context_for(lane, &model, &ContextBudget::default(), store).window;
        (w.tokens, w.source)
    }

    #[test]
    fn the_first_source_that_knows_decides() {
        let auto = LaneModelOptions::default();
        let store = server_with(32_768);
        let quiet = silent();
        for store in [&store, &quiet] {
            store.record(&Place::new(&local(), None, "example", None), 6_144).unwrap();
        }

        assert_eq!(window(&set(24_000), &local(), &store), (24_000, WindowSource::Setting));
        assert_eq!(window(&auto, &local(), &store), (32_768, WindowSource::Server));
        assert_eq!(window(&auto, &local(), &quiet), (6_144, WindowSource::Learned));
        assert_eq!(window(&auto, &vertex("gemini-4-neon"), &silent()), (GEMINI_WINDOW, WindowSource::Known));
        assert_eq!(window(&auto, &local(), &silent()), (32_768, WindowSource::Assumed));
    }

    #[test]
    fn a_server_nobody_knows_keeps_the_small_careful_budget() {
        let base = ContextBudget::default();
        let context = LaneModelOptions::default().context_for(&local(), "example", &base, &silent());
        assert_eq!(context.budget, base.with_window(32_768));
        assert_eq!(context.window.to_string(), "32,768 tokens, a careful guess, because Eva does not know how much this model holds");
    }

    #[test]
    fn a_very_large_window_is_used_up_to_the_limit_unless_a_person_sets_more() {
        let auto = LaneModelOptions::default();
        assert_eq!(window(&auto, &local(), &server_with(262_144)), (AUTOMATIC_LIMIT, WindowSource::Limit));
        assert_eq!(window(&set(262_144), &local(), &server_with(262_144)), (262_144, WindowSource::Setting));
        // The price of this one doubles above 200,000 tokens.
        let pro = auto.context_for(&vertex("gemini-3.1-pro-preview"), "gemini-3.1-pro-preview", &ContextBudget::default(), &silent());
        assert!((130_000..=160_000).contains(&pro.budget.compact_threshold()));
        assert_eq!(pro.window.to_string(), "200,000 tokens, the most Eva uses unless you set more");
        // Setting more does not help when the server has no more than this.
        let base = ContextBudget::default();
        let full = set(262_144).context_for(&local(), "example", &base, &server_with(AUTOMATIC_LIMIT));
        assert_eq!(full.window.to_string(), "200,000 tokens, as the server reports");
    }

    #[test]
    fn a_model_with_one_price_for_every_length_gets_its_whole_window_unless_a_person_sets_less() {
        let of = |options: LaneModelOptions| options.context_for(&vertex("gemini-4-neon"), "gemini-4-neon", &ContextBudget::default(), &silent());
        let whole = of(LaneModelOptions::default());
        assert_eq!(whole.window.to_string(), "1,048,576 tokens, known for this model");
        assert!((700_000..=GEMINI_WINDOW * 8 / 10).contains(&whole.budget.compact_threshold()), "{:?}", whole.budget);
        let less = of(LaneModelOptions { context_window: Some(("large".into(), 200_000)), ..Default::default() });
        assert_eq!(less.window.to_string(), "200,000 tokens, as set for this model");
        assert_eq!(window(&LaneModelOptions::default(), &vertex("gemini-2.5-pro"), &silent()), (AUTOMATIC_LIMIT, WindowSource::Limit));
    }

    #[test]
    fn room_is_made_below_the_limit_whoever_set_it_and_the_whole_answer_fits() {
        for (setting, limit) in [(8_192, 8_192), (32_768, 32_768), (200_000, 200_000), (1_048_576, 1_048_576), (0, AUTOMATIC_LIMIT)] {
            for answer in [2_048, 8_192] {
                let options = LaneModelOptions { default_answer_budget: answer, ..if setting > 0 { set(setting) } else { Default::default() } };
                let budget = options.context_for(&local(), "example", &ContextBudget::default(), &server_with(1_048_576)).budget;
                assert_eq!(budget.window_tokens, limit);
                assert!(budget.compact_threshold() * 10 <= limit * 8, "{limit}: {budget:?}");
                assert!(budget.compact_threshold() + budget.reserve_for_reply <= limit, "{limit}: {budget:?}");
            }
        }
    }

    #[test]
    fn a_fact_needs_the_exact_model_at_the_vendors_own_address() {
        let auto = LaneModelOptions::default();
        for id in ["google/gemini-4-neon", "gemini-4-neon@default"] {
            assert_eq!(window(&auto, &vertex(id), &silent()).1, WindowSource::Known, "{id}");
        }
        assert_eq!(window(&auto, &vertex("gemini-9-new"), &silent()), (65_536, WindowSource::Assumed));
        let proxy = LaneModelOptions { vertex_base_url: Some("https://example.com".into()), ..Default::default() };
        assert_eq!(window(&proxy, &vertex("gemini-4-neon"), &silent()).1, WindowSource::Assumed);
        let mut elsewhere = local();
        if let LaneKind::OpenAi { model, .. } = &mut elsewhere.kind {
            *model = "gemini-4-neon".into();
        }
        assert_eq!(window(&auto, &elsewhere, &silent()), (32_768, WindowSource::Assumed));
    }

    #[test]
    fn a_setting_is_for_one_lane_and_cannot_make_a_server_hold_more() {
        assert_eq!(window(&set(32_768), &vertex("gemini-4-neon"), &silent()).1, WindowSource::Known);
        assert_eq!(window(&set(32_768), &local(), &server_with(16_384)), (16_384, WindowSource::Server));
        assert_eq!(window(&set(100), &local(), &silent()), (32_768, WindowSource::Assumed));
    }

    #[test]
    fn a_limit_learned_under_a_setting_counts_until_the_setting_changes() {
        let store = silent();
        store.record(&Place::new(&local(), None, "example", Some(32_768)), 20_000).unwrap();
        assert_eq!(window(&set(32_768), &local(), &store), (20_000, WindowSource::Learned));
        assert_eq!(window(&set(24_000), &local(), &store), (24_000, WindowSource::Setting));
    }

    #[test]
    fn a_limit_belongs_to_the_model_and_the_address_it_was_learned_at() {
        let auto = LaneModelOptions::default();
        let store = silent();
        store.record(&Place::new(&local(), None, "example", None), 6_144).unwrap();
        let mut other_model = local();
        let mut other_address = local();
        if let LaneKind::OpenAi { model, .. } = &mut other_model.kind {
            *model = "another".into();
        }
        if let LaneKind::OpenAi { base_url, .. } = &mut other_address.kind {
            *base_url = "http://127.0.0.1:9090".into();
        }
        assert_eq!(window(&auto, &local(), &store).0, 6_144);
        assert_eq!(window(&auto, &other_model, &store).0, 32_768);
        assert_eq!(window(&auto, &other_address, &store).0, 32_768);
    }

    #[test]
    fn a_server_is_asked_with_its_key_and_behind_evas_relay_only_without_one() {
        let store = server_with(65_536);
        let relay = "http://127.0.0.1:50000/one-time-path/v1";
        for (key, address, behind, expected) in [
            ("secret", "http://127.0.0.1:8080", "", (65_536, WindowSource::Server)),
            ("held by the relay", relay, "http://127.0.0.1:8080", (32_768, WindowSource::Assumed)),
            ("", relay, "http://127.0.0.1:8080", (65_536, WindowSource::Server)),
        ] {
            let mut lane = local();
            if let LaneKind::OpenAi { api_key, base_url, service, .. } = &mut lane.kind {
                (*api_key, *base_url, *service) = (key.into(), address.into(), behind.into());
            }
            assert_eq!(window(&LaneModelOptions::default(), &lane, &store), expected, "{key} {address}");
        }
        window(&LaneModelOptions::default(), &vertex("gemini-4-neon"), &store);
    }

    #[test]
    fn a_budget_the_caller_made_is_kept_and_only_a_learned_limit_lowers_it() {
        let auto = LaneModelOptions::default();
        let own = ContextBudget::new(24_000, 3_000, 0.7);
        let lane = vertex("gemini-4-neon");
        let first = auto.context_for(&lane, "gemini-4-neon", &own, &silent());
        assert_eq!(first.budget, own);
        let store = silent();
        store.record(&first.place, 6_000).unwrap();
        let next = auto.context_for(&lane, "gemini-4-neon", &own, &store).budget;
        assert_eq!(next, ContextBudget::new(6_000, 1_500, 0.7));
    }

    #[test]
    fn a_large_answer_limit_leaves_most_of_the_window_to_the_conversation() {
        let work = LaneModelOptions { default_answer_budget: 8_192, ..Default::default() };
        let budget = |tokens| work.context_for(&local(), "example", &ContextBudget::default(), &server_with(tokens)).budget;
        assert_eq!(budget(8_192).reserve_for_reply, 2_048);
        assert_eq!(budget(65_536).reserve_for_reply, 8_192);
    }

    #[test]
    fn an_own_server_without_a_size_starts_from_32k_and_hosted_services_stay_untouched() {
        let auto = LaneModelOptions::default();
        for (address, key) in [
            ("http://127.0.0.1:8080", ""),
            ("http://127.0.0.1:8080", "secret"),
            ("http://192.0.2.10:8080/v1", ""),
            ("http://192.0.2.10:8080/v1", "secret"),
        ] {
            let mut lane = local();
            if let LaneKind::OpenAi { base_url, api_key, .. } = &mut lane.kind {
                (*base_url, *api_key) = (address.into(), key.into());
            }
            assert_eq!(window(&auto, &lane, &silent()), (32_768, WindowSource::Assumed), "{address} {key}");
        }
        // Reported, learned and explicit sizes still win over the 32,768 start.
        assert_eq!(window(&auto, &local(), &server_with(8_192)), (8_192, WindowSource::Server));
        assert_eq!(window(&set(8_192), &local(), &silent()), (8_192, WindowSource::Setting));
        let learned = silent();
        learned.record(&Place::new(&local(), None, "example", None), 16_384).unwrap();
        assert_eq!(window(&auto, &local(), &learned), (16_384, WindowSource::Learned));
        // Hosted services and Vertex keep their existing assumed window.
        assert_eq!(window(&auto, &hosted("demo/unheard-of"), &silent()), (65_536, WindowSource::Assumed));
        assert_eq!(window(&auto, &vertex("gemini-9-new"), &silent()), (65_536, WindowSource::Assumed));
    }
}

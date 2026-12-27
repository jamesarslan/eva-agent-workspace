//! What the services say about their models: how much each one holds, how long an answer can be and
//! which effort levels it takes. It comes from the list of the service itself and is kept in a file
//! in the data folder, so that every part of Eva goes by the same evidence.
//!
//! A person's own server says what it has loaded when it is asked (see [`crate::context_store`]).
//! Its list may show what a model was trained with, so that number is not used.

mod families;

pub(crate) use families::longest_answer as known_answer;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eva_endpoints::{is_dated, lists_without_key, ModelFacts, Thinking};
use eva_model_api::Service as Api;
use eva_router::{clamp_effort, gemini_effort_levels, is_own_server, openai_effort_levels, Lane, LaneKind, EFFORT_LEVELS};
use serde::{Deserialize, Serialize};

use crate::context_store::{is_relay, without_secrets, write_atomic_json};
use crate::plan;

/// File name in the data folder.
pub const MODEL_FACTS_FILENAME: &str = "model-facts.json";
/// The place of the models of a ChatGPT plan. Codex lists them, and every plan has the same ones.
pub const CHATGPT: &str = "chatgpt";

/// A list that is older than this is read again while the turn goes on.
const STALE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// A service that gave no list is not asked with every message.
const AGAIN: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Service {
    /// When it gave its list, in seconds since 1970.
    listed_at: u64,
    models: BTreeMap<String, ModelFacts>,
}

impl Service {
    fn about(&self, model: &str) -> Option<&ModelFacts> {
        let plain = self.models.get(model).or_else(|| {
            let (base, _) = model.rsplit_once(':')?;
            (!base.is_empty() && !base.contains(':')).then(|| self.models.get(base)).flatten()
        });
        plain.or_else(|| self.models.iter().rfind(|(listed, _)| is_dated(listed, model)).map(|(_, facts)| facts))
    }
}

#[derive(Debug, Default)]
struct All {
    file: Option<PathBuf>,
    services: BTreeMap<String, Service>,
    asked: BTreeMap<String, Instant>,
}

static ALL: Mutex<All> = Mutex::new(All { file: None, services: BTreeMap::new(), asked: BTreeMap::new() });

fn all() -> MutexGuard<'static, All> {
    ALL.lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Keep what services say in `dir`, and start with what is there. A file that cannot be read is no
/// reason to stop: the services are asked again.
pub fn keep_facts_in(dir: &Path) {
    let file = dir.join(MODEL_FACTS_FILENAME);
    let saved = std::fs::read_to_string(&file).ok().and_then(|raw| serde_json::from_str(&raw).ok());
    let mut all = all();
    all.services.extend(saved.unwrap_or_else(BTreeMap::<String, Service>::new));
    all.file = Some(file);
}

/// Remember the list that the service at `address` gave now. It replaces the one before.
pub fn learn_facts(address: &str, models: Vec<(String, ModelFacts)>) {
    if models.is_empty() {
        return;
    }
    let mut all = all();
    let service = Service { listed_at: now(), models: models.into_iter().collect() };
    all.services.insert(without_secrets(address), service);
    if let Some(file) = all.file.clone() {
        let mut services = all.services.clone();
        // Another program of Eva may have learned about other services meanwhile.
        let saved = std::fs::read_to_string(&file).ok().and_then(|raw| serde_json::from_str(&raw).ok());
        for (address, service) in saved.unwrap_or_else(BTreeMap::<String, Service>::new) {
            services.entry(address).or_insert(service);
        }
        // Without the file the next start asks again.
        let _ = write_atomic_json(&file, &services);
    }
}

/// What the service at `address` said about `model`. A name such as `demo:nitro` asks OpenRouter
/// for the model `demo` in another way, and only some of those are in its list.
pub fn model_facts(address: &str, model: &str) -> Option<ModelFacts> {
    let mut facts = all().services.get(&without_secrets(address))?.about(model).cloned()?;
    if crate::prices::is_canonical_openrouter(address) && crate::prices::is_openrouter_nitro_model(model) {
        facts.input_price = None;
        facts.output_price = None;
        facts.cache_read_price = None;
        facts.cache_write_price = None;
    }
    Some(facts)
}

/// The names of the models in the last list of the service at `address`.
pub fn listed_models(address: &str) -> Vec<String> {
    let all = all();
    let models = all.services.get(&without_secrets(address)).into_iter().flat_map(|service| service.models.keys());
    models.filter(|model| !model.is_empty()).cloned().collect()
}

/// Ask the service at `address` for its list when Eva knows nothing about `model`, or read it again
/// in the background when it is old. `key` is the one that requests to this service carry.
pub fn ensure_facts(address: &str, key: &str, model: &str) {
    if key.is_empty() && !lists_without_key(address) {
        return;
    }
    let place = without_secrets(address);
    let known = {
        let mut all = all();
        let service = all.services.get(&place);
        let known = service.is_some_and(|s| s.about(model).is_some());
        // A list kept by an earlier version of Eva does not say which models take video, or a PDF.
        let any = |s: &Service, says: fn(&ModelFacts) -> bool| s.models.values().any(says);
        let whole = |s: &Service| match Api::at(address) {
            Some(Api::Anthropic) => any(s, |m| m.pdfs.is_some()),
            _ => !lists_without_key(address) || any(s, |m| m.video.is_some()),
        };
        let fresh = service.is_some_and(|s| whole(s) && Duration::from_secs(now().saturating_sub(s.listed_at)) < STALE);
        if (known && fresh) || all.asked.get(&place).is_some_and(|at| at.elapsed() < AGAIN) {
            return;
        }
        all.asked.insert(place, Instant::now());
        known
    };
    let (address, key) = (address.to_string(), key.to_string());
    let ask = move || learn_facts(&address, eva_endpoints::ask_facts(&address, &key).unwrap_or_default());
    if known {
        std::thread::spawn(ask);
    } else {
        ask();
    }
}

/// Whether Eva can send a video to the model of `lane`: a Gemini model at Google, or a model whose
/// service names video among what it takes. A person's own server gets pictures instead, because
/// these servers leave the sound out.
pub fn takes_video(lane: &Lane) -> bool {
    match &lane.kind {
        LaneKind::Vertex { .. } => true,
        LaneKind::OpenAi { model, .. } if at_service(lane) => {
            ensure_for(lane, model.trim());
            model_facts(lane.kind.service_url(), model.trim()).is_some_and(|facts| facts.video == Some(true))
        }
        _ => false,
    }
}

/// Whether the model of `lane` sees pictures, as far as somebody says so: the list of its service, or
/// the person's own server, which is asked now.
pub fn takes_pictures(lane: &Lane) -> Option<bool> {
    match &lane.kind {
        LaneKind::Vertex { .. } => Some(true),
        LaneKind::OpenAi { model, .. } if at_service(lane) => {
            ensure_for(lane, model.trim());
            model_facts(lane.kind.service_url(), model.trim())?.images
        }
        LaneKind::ChatGpt { account, model, .. } => model_facts(&plan::place(account), model.trim())?.images,
        LaneKind::OpenAi { base_url, api_key, service, .. } if service.trim().is_empty() && !is_relay(&without_secrets(base_url)) => {
            eva_endpoints::ask_pictures(base_url, api_key.trim())
        }
        _ => None,
    }
}

/// [`ensure_facts`] for the model of a lane that goes to a service itself.
pub(crate) fn ensure_for(lane: &Lane, model: &str) {
    if let Some((address, key)) = asked_by_the_turn(lane) {
        ensure_facts(address, key, model);
    }
}

/// The service that a turn on `lane` asks, and the key for it. Behind Eva's own relay the turn asks
/// nobody: only the relay has the account, and it decides whether to ask.
fn asked_by_the_turn(lane: &Lane) -> Option<(&str, &str)> {
    let LaneKind::OpenAi { base_url, api_key, service, .. } = &lane.kind else { return None };
    let relayed = !service.trim().is_empty() || is_relay(&without_secrets(base_url));
    (!relayed && at_service(lane)).then_some((base_url.as_str(), api_key.trim()))
}

/// Whether the model of `lane` runs at a service and not on a person's own computer. An address
/// that Eva does not know is a service when it has a secure address and wants a key.
pub(crate) fn at_service(lane: &Lane) -> bool {
    let LaneKind::OpenAi { api_key, .. } = &lane.kind else { return false };
    is_service(lane.kind.service_url(), !api_key.trim().is_empty())
}

pub(crate) fn is_service(address: &str, has_key: bool) -> bool {
    !is_own_server(address) || (has_key && address.trim().starts_with("https://"))
}

fn listed_efforts(address: &str, model: &str) -> Option<Vec<String>> {
    model_facts(address, model)?.efforts
}

/// The effort levels that a person can choose for `model` at a service, weakest first. From its
/// list, or else from what Eva ships about the service or this kind of model. Empty when it takes
/// none, or nobody knows.
pub fn service_levels(address: &str, model: &str) -> Vec<&'static str> {
    if let Some(efforts) = listed_efforts(address, model) {
        return EFFORT_LEVELS.into_iter().filter(|level| efforts.iter().any(|known| known == level)).collect();
    }
    match openai_effort_levels(address) {
        [] => families::levels(address, model),
        levels => levels.to_vec(),
    }
}

/// The levels a person can choose for `lane`.
pub fn lane_levels(lane: &Lane) -> Vec<&'static str> {
    match &lane.kind {
        LaneKind::Vertex { model, .. } => gemini_effort_levels(model).to_vec(),
        LaneKind::OpenAi { model, .. } => service_levels(lane.kind.service_url(), model.trim()),
        LaneKind::Codex { model, .. } => service_levels(CHATGPT, model.trim()),
        LaneKind::ChatGpt { account, model, .. } => service_levels(&plan::place(account), model.trim()),
        LaneKind::Cli { .. } => Vec::new(),
    }
}

/// What a service takes for `wanted`: that level, or the nearest one that the model has. Empty when
/// nothing was chosen, or the model takes no level.
pub fn service_effort(address: &str, model: &str, wanted: &str) -> &'static str {
    clamp_effort(&service_levels(address, model), wanted)
}

/// The levels for a request to a service, when Eva has evidence about this model.
pub(crate) fn thinking_at_service(address: &str, model: &str) -> Option<Thinking> {
    if let Some(efforts) = listed_efforts(address, model) {
        return Some(if efforts.is_empty() { Thinking::NoLevels } else { Thinking::Levels(sorted(efforts)) });
    }
    let levels = service_levels(address, model);
    (!levels.is_empty()).then(|| Thinking::Levels(levels.into_iter().map(str::to_string).collect()))
}

/// Services list their levels in different orders. The first one here is the lowest.
fn sorted(mut efforts: Vec<String>) -> Vec<String> {
    let rank = |name: &String| match name.as_str() {
        "none" => 0,
        "minimal" => 1,
        name => EFFORT_LEVELS.iter().position(|level| *level == name).map_or(usize::MAX, |at| at + 2),
    };
    efforts.sort_by_key(rank);
    efforts
}

/// Whether the model of `lane` runs on this computer or in the person's own network. Eva's relay is
/// on this computer too: when it stands between and the lane names no service, nobody knows.
pub(crate) fn runs_nearby(lane: &Lane) -> bool {
    let LaneKind::OpenAi { base_url, .. } = &lane.kind else { return false };
    let address = lane.kind.service_url();
    let hidden = address == base_url && is_relay(&without_secrets(base_url));
    !hidden && eva_harness::is_nearby(address)
}

/// Look up `model` in a cached public catalog (such as OpenRouter's `/models` list), matching both
/// full vendor-prefixed IDs (`openai/gpt-5.4`) and normalized bare model names (`gpt-5.4`).
pub(crate) fn find_catalog_facts(catalog_url: &str, model: &str) -> Option<(u64, ModelFacts)> {
    let all = all();
    let service = all.services.get(&without_secrets(catalog_url))?;
    if let Some(exact) = service.about(model) {
        return Some((service.listed_at, exact.clone()));
    }
    let want = crate::prices::canonical_model_key(model);
    if want.is_empty() {
        return None;
    }
    let find_key = |needle: &str| {
        let needle_dot = needle.replace('-', ".");
        service.models.iter().find_map(|(listed, facts)| {
            let key = crate::prices::canonical_model_key(listed);
            let matched = key == needle || key.replace('-', ".") == needle_dot;
            matched.then(|| (service.listed_at, facts.clone()))
        })
    };
    find_key(&want).or_else(|| crate::prices::strip_effort_suffix(&want).and_then(find_key))
}

/// Refresh OpenRouter's public `/models` list in the background when missing or older than a week.
/// Never blocks the caller and never runs more often than every 10 minutes on failure.
pub fn ensure_openrouter_prices() {
    let address = crate::prices::OPENROUTER_URL;
    let place = without_secrets(address);
    let should_ask = {
        let mut all = all();
        let fresh = all.services.get(&place).is_some_and(|s| {
            !s.models.is_empty() && Duration::from_secs(now().saturating_sub(s.listed_at)) < STALE
        });
        if fresh || all.asked.get(&place).is_some_and(|at| at.elapsed() < AGAIN) {
            false
        } else {
            all.asked.insert(place, Instant::now());
            true
        }
    };
    if should_ask {
        std::thread::spawn(move || {
            learn_facts(address, eva_endpoints::ask_facts(address, "").unwrap_or_default());
        });
    }
}

/// What a million tokens of the prompt and of the answer cost on a paid `lane`, in US dollars.
/// Returns `None` for plan lanes, nearby servers, or models whose price is not known.
pub fn lane_price(lane: &Lane) -> Option<(f64, f64)> {
    if matches!(lane.kind, LaneKind::Codex { .. } | LaneKind::ChatGpt { .. } | LaneKind::Cli { .. })
        || runs_nearby(lane)
    {
        return None;
    }
    let price = crate::prices::lane_model_price(lane)?;
    Some((price.input, price.output))
}

/// What a model of this kind usually holds, when its service does not say.
pub fn usual_context(model: &str) -> Option<usize> {
    families::of(model).map(|family| family.context)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(context: u64, efforts: Option<&[&str]>) -> ModelFacts {
        let efforts = efforts.map(|names| names.iter().map(|name| name.to_string()).collect());
        ModelFacts { context: Some(context), efforts, ..Default::default() }
    }

    #[test]
    fn the_list_of_the_service_comes_before_what_eva_ships() {
        let address = "https://openrouter.ai/api/v1";
        assert_eq!(service_levels(address, "facts-test/unlisted"), EFFORT_LEVELS);
        learn_facts(address, vec![
            ("facts-test/some".into(), facts(65_536, Some(&["high", "none", "low"]))),
            ("facts-test/none".into(), facts(65_536, Some(&[]))),
            ("facts-test/quiet".into(), facts(65_536, None)),
        ]);
        assert_eq!(service_levels(address, "facts-test/some"), ["low", "high"]);
        assert_eq!(service_effort(address, "facts-test/some", "xhigh"), "high");
        assert_eq!(service_effort(address, "facts-test/some", ""), "");
        assert!(service_levels(address, "facts-test/none").is_empty());
        assert_eq!(thinking_at_service(address, "facts-test/none"), Some(Thinking::NoLevels));
        assert_eq!(service_levels(address, "facts-test/quiet"), EFFORT_LEVELS);
        let anthropic = "https://api.anthropic.com/v1";
        learn_facts(anthropic, vec![("claude-facts-test".into(), facts(65_536, Some(&["low", "high"])))]);
        assert_eq!(service_levels(anthropic, "claude-facts-test"), ["low", "high"]);
        assert!(service_levels(anthropic, "claude-facts-unlisted").is_empty());
        let lowest = ["none", "low", "high"].map(String::from).to_vec();
        assert_eq!(thinking_at_service(address, "facts-test/some"), Some(Thinking::Levels(lowest)));
    }

    #[test]
    fn a_turn_asks_a_service_itself_but_nobody_when_a_relay_stands_between() {
        let lane = |base_url: &str, api_key: &str, service: &str| Lane {
            id: "demo".into(),
            label: "Demo".into(),
            enabled: true,
            kind: LaneKind::OpenAi {
                base_url: base_url.into(),
                model: "demo".into(),
                api_key: api_key.into(),
                service: service.into(),
            },
            purposes: Vec::new(),
            limits: Default::default(),
            read_only: false,
        };
        let service = "https://openrouter.ai/api/v1";
        assert_eq!(asked_by_the_turn(&lane(service, " demo-key ", "")), Some((service, "demo-key")));
        let relay = format!("http://127.0.0.1:9/{}/v1", "a".repeat(43));
        assert_eq!(asked_by_the_turn(&lane(&relay, "held-by-eva", service)), None);
        assert_eq!(asked_by_the_turn(&lane(&relay, "held-by-eva", "")), None);
        assert_eq!(asked_by_the_turn(&lane("http://127.0.0.1:8080/v1", "", "")), None);
    }

    #[test]
    fn a_list_survives_a_restart_and_keeps_other_services() {
        let dir = std::env::temp_dir().join(format!("eva-facts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let other = r#"{"https://other.example.com":{"listed_at":1,"models":{"demo":{"context":4096}}}}"#;
        std::fs::write(dir.join(MODEL_FACTS_FILENAME), other).unwrap();
        keep_facts_in(&dir);
        learn_facts("https://name:secret@facts.example.com/v1/?key=secret", vec![("demo".into(), facts(32_768, None))]);
        let raw = std::fs::read_to_string(dir.join(MODEL_FACTS_FILENAME)).unwrap();
        let saved: BTreeMap<String, Service> = serde_json::from_str(&raw).unwrap();
        assert_eq!(saved["https://facts.example.com"].models["demo"].context, Some(32_768));
        assert_eq!(saved["https://other.example.com"].models["demo"].context, Some(4_096));
        assert!(!raw.contains("secret"));
        assert_eq!(model_facts("https://facts.example.com/v1", "demo").unwrap().context, Some(32_768));
        all().file = None;
        let _ = std::fs::remove_dir_all(&dir);
    }
}

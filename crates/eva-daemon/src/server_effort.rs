//! The effort levels of models on a person's own server, for every list and form that shows them.
//!
//! A server says which levels it takes at the start of a turn and when a list of models is shown.
//! The lists themselves use what was said last and wait for no server, except a moment for one that
//! was never asked.

use std::collections::BTreeMap;
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use eva_router::{Lane, LaneKind};
use eva_turns::{decide_effort, known_thinking, lane_levels, offered_levels, on_own_server, Thinking};

use crate::local::SharedProviderRecord;

/// The choice that leaves the level to the model itself.
pub(crate) const MODELS_OWN: &str = "default";

/// How long an answer is good enough for a list.
const FRESH: Duration = Duration::from_secs(60);
/// The most a list waits for servers that were never asked.
const FIRST_WAIT: Duration = Duration::from_millis(400);

/// A model at an address, as a turn asks for it.
pub(crate) type Place = (String, String);

static ASKED: Mutex<BTreeMap<Place, Instant>> = Mutex::new(BTreeMap::new());

/// What a person can choose for one message. Empty when the server takes no level or did not say.
pub(crate) fn choices(address: &str, model: &str) -> Vec<&'static str> {
    let mut levels = offered_levels(&known_thinking(address, model)).unwrap_or_default();
    if !levels.is_empty() {
        levels.push(MODELS_OWN);
    }
    levels
}

/// What a form can save. Nothing is ruled out while the server did not say what it takes.
pub(crate) fn savable(address: &str, model: &str) -> Vec<&'static str> {
    match known_thinking(address, model) {
        Thinking::Unknown => eva_router::EFFORT_LEVELS.into_iter().chain([MODELS_OWN]).collect(),
        _ => choices(address, model),
    }
}

/// The level a message without a choice of its own gets. Empty for the model's own.
pub(crate) fn usual(address: &str, model: &str, saved: &str) -> String {
    decide_effort(saved, &known_thinking(address, model)).level
}

/// Where the model of `lane` runs, when that is a person's own server.
pub(crate) fn place(lane: &Lane) -> Option<Place> {
    let LaneKind::OpenAi { model, .. } = &lane.kind else { return None };
    on_own_server(lane).then(|| (lane.kind.service_url().to_string(), model.trim().to_string()))
}

/// The lanes with the level each one gets in a request that does not go through a turn of Eva
/// Native. Such a small request asks no server first, so it goes by what was said before.
pub(crate) fn decided(lanes: &[Lane]) -> Vec<Lane> {
    let mut lanes = lanes.to_vec();
    for lane in &mut lanes {
        if let Some((address, model)) = place(lane) {
            lane.limits.thinking_level = usual(&address, &model, &lane.limits.thinking_level);
        }
    }
    lanes
}

/// Set the level that a person chose, empty or `default` for the model's own. A person's own server
/// says at the start of a turn which levels it takes.
pub(crate) fn choose(lane: &mut Lane, level: &str) {
    let models_own = matches!(level, "" | MODELS_OWN);
    if on_own_server(lane) || !lane_levels(lane).is_empty() || matches!(lane.kind, LaneKind::Codex { .. } | LaneKind::ChatGpt { .. }) {
        // A blank native level now means to pick High if available. Vertex
        // already applies that preference in config, where blank means its own.
        let own = if matches!(lane.kind, LaneKind::Vertex { .. }) { "" } else { MODELS_OWN };
        lane.limits.thinking_level = if models_own { own } else { level }.into();
    }
}

/// The level in `thinking:high`, chosen for a whole Work session.
pub(crate) fn for_session(choice: &str) -> Option<&str> {
    choice.trim().strip_prefix("thinking:").filter(|level| *level == MODELS_OWN || eva_router::EFFORT_LEVELS.contains(level))
}

/// Where the enabled models of these lanes and accounts run, for [`refresh`]. Only servers that need
/// no key are asked.
pub(crate) fn places(lanes: &[Lane], accounts: &[SharedProviderRecord]) -> Vec<Place> {
    let keyless = |lane: &&Lane| matches!(&lane.kind, LaneKind::OpenAi { api_key, .. } if api_key.trim().is_empty());
    let saved = accounts.iter().filter(|rec| rec.enabled && rec.keyless && rec.on_own_server());
    lanes
        .iter()
        .filter(|lane| lane.enabled)
        .filter(keyless)
        .filter_map(place)
        .chain(saved.map(|rec| (rec.api_base(), rec.model.clone())))
        .collect()
}

/// Ask these servers again when their last answer is old, each on its own thread.
pub(crate) fn refresh(places: Vec<Place>) {
    let now = Instant::now();
    let (heard, answers) = mpsc::channel();
    let mut never_asked = 0;
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    for place in places {
        let last = asked.get(&place).copied();
        if last.is_some_and(|at| now.duration_since(at) < FRESH) {
            continue;
        }
        asked.insert(place.clone(), now);
        never_asked += usize::from(last.is_none());
        let heard = last.is_none().then(|| heard.clone());
        std::thread::spawn(move || {
            eva_turns::ask_server(&place.0, &place.1);
            if let Some(heard) = heard {
                let _ = heard.send(());
            }
        });
    }
    drop(asked);
    for _ in 0..never_asked {
        if answers.recv_timeout(FIRST_WAIT.saturating_sub(now.elapsed())).is_err() {
            break;
        }
    }
}

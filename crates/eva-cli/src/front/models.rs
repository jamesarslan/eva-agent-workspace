//! Which model answers: the choice at the start, and the one list to choose another from. Eva never
//! takes another model by itself.

use super::last::Last;
use crate::harness_cmd::{decode_session_model, usable, HarnessCommonArgs};
use crate::settings_cmd::{load_settings, Provider, SettingsOverrides, ValueSource};
use crate::ConfiguredLane;
use eva_doctor::LaneKeySource;
use eva_harness::Session;
use eva_plugins::sign_ins::OPENROUTER;
use eva_router::{ApiKey, Lane, LaneKind, LaneLimits};
use eva_tui::{Choice, Keys, Paint, Row, Screen, Table, Took};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

/// A model and where it answers: a lane, a server, an account, or Vertex AI. It is enough to reach
/// exactly this one again. Never a key.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Chosen {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) lane: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) server: String,
    /// The variable of the environment that holds the key for the server.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) key_env: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) account: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) provider: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) project: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) location: String,
    /// A vendor coding program (`claude`, `agy`, `copilot`, …) answering directly in this folder.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) program: String,
    /// The name that the server knows. Empty for the usual one of that place.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) model: String,
    /// The name for the person.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) effort: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) cost: String,
}

impl std::fmt::Debug for Chosen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chosen")
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("effort", &self.effort)
            .finish_non_exhaustive()
    }
}

fn text(value: &Option<String>) -> String {
    value.as_deref().unwrap_or("").trim().to_string()
}

impl Chosen {
    /// What the options say. `None` when they name neither a place nor a model.
    pub(crate) fn of_args(args: &HarnessCommonArgs) -> Option<Self> {
        let chosen = Self {
            lane: text(&args.lane),
            server: text(&args.server),
            account: text(&args.account),
            provider: args.provider.map(|p| p.as_str().to_string()).unwrap_or_default(),
            project: text(&args.project),
            location: text(&args.location),
            model: text(&args.model),
            effort: text(&args.thinking),
            ..Self::default()
        };
        (chosen.has_place() || !chosen.model.is_empty()).then_some(chosen)
    }

    /// The model that a chat was last answered by. `None` when the file does not say where.
    pub(crate) fn of_chat(session: &Session) -> Option<Self> {
        Self::of_header(session.model()?, session.settings())
    }

    /// Decode a saved session header `(model, settings)` into a [`Chosen`].
    pub(crate) fn of_header(raw_model: &str, settings: &BTreeMap<String, String>) -> Option<Self> {
        let (provider, model) = decode_session_model(raw_model.trim());
        let kept = |name: &str| settings.get(name).cloned().unwrap_or_default();
        let program = kept("program");
        let name = if !program.is_empty() { kept("program_name") } else { String::new() };
        let model = if !program.is_empty() && model == program { String::new() } else { model.into() };
        let chosen = Self {
            lane: kept("lane"),
            server: kept("server"),
            key_env: kept("key_env"),
            account: kept("account"),
            provider: if provider == Provider::Local { String::new() } else { provider.as_str().into() },
            project: kept("project"),
            location: kept("location"),
            program,
            model,
            name,
            effort: clean_effort(&kept("thinking")),
            ..Self::default()
        };
        chosen.has_place().then_some(chosen)
    }

    pub(crate) fn is_program(&self) -> bool {
        !self.program.is_empty()
    }

    pub(crate) fn has_place(&self) -> bool {
        [&self.lane, &self.server, &self.account, &self.provider, &self.project, &self.program].iter().any(|place| !place.is_empty())
    }

    /// Apply a `--model` request without an explicit place onto the saved place of a resumed chat,
    /// keeping its lane, server, key, account, provider, project, location and program.
    pub(crate) fn on_saved(&self, saved: &Self) -> Self {
        Self {
            model: if self.model.is_empty() { saved.model.clone() } else { self.model.clone() },
            name: String::new(),
            effort: if self.effort.is_empty() { saved.effort.clone() } else { self.effort.clone() },
            location: if self.location.is_empty() { saved.location.clone() } else { self.location.clone() },
            cost: String::new(),
            ..saved.clone()
        }
    }

    /// The same model at the same place, whatever its effort.
    pub(crate) fn same(&self, other: &Self) -> bool {
        let place = |c: &Self| [&c.lane, &c.server, &c.key_env, &c.account, &c.provider, &c.project, &c.location, &c.program].map(|text| text.trim_end_matches('/').to_string());
        let lane = !self.lane.is_empty() && self.lane == other.lane;
        // Without a model it is the lane's own one, which has its name. The key of the lane reaches others too.
        let named = self.name.is_empty() || other.name.is_empty() || self.name == other.name;
        let model = self.model == other.model || lane && named && (self.model.is_empty() || other.model.is_empty());
        model && (lane || place(self) == place(other))
    }

    /// The options that reach exactly this model, with everything else as it was asked for.
    pub(crate) fn args(&self, base: &HarnessCommonArgs) -> HarnessCommonArgs {
        let some = |text: &String| Some(text.clone()).filter(|text| !text.is_empty());
        let lane = some(&self.lane);
        let alone = lane.is_none();
        HarnessCommonArgs {
            server: some(&self.server).filter(|_| alone),
            account: some(&self.account).filter(|_| alone),
            provider: Provider::parse(&self.provider).ok().filter(|_| alone),
            project: some(&self.project).filter(|_| alone),
            location: some(&self.location).filter(|_| alone),
            key_env: some(&self.key_env).filter(|_| alone),
            lane,
            model: some(&self.model),
            thinking: some(&self.effort).or_else(|| base.thinking.clone()),
            continue_session: false,
            session: None,
            ..base.clone()
        }
    }

    /// Apply this choice to `args`, keeping session continuation and any explicit thinking level.
    pub(crate) fn apply_to(&self, args: &mut HarnessCommonArgs) {
        let some = |text: &String| Some(text.clone()).filter(|text| !text.is_empty());
        if !self.program.is_empty() {
            args.server = None;
            args.account = None;
            args.provider = None;
            args.project = None;
            args.location = None;
            args.key_env = None;
            args.lane = None;
            args.model = Some(if self.model.is_empty() { self.program.clone() } else { format!("{}/{}", self.program, self.model) });
            args.thinking = args.thinking.clone().or_else(|| some(&self.effort));
            return;
        }
        let lane = some(&self.lane);
        let alone = lane.is_none();
        args.server = some(&self.server).filter(|_| alone);
        args.account = some(&self.account).filter(|_| alone);
        args.provider = Provider::parse(&self.provider).ok().filter(|_| alone);
        args.project = some(&self.project).filter(|_| alone);
        args.location = some(&self.location).filter(|_| alone);
        args.key_env = some(&self.key_env).filter(|_| alone);
        args.lane = lane;
        args.model = some(&self.model);
        args.thinking = args.thinking.clone().or_else(|| some(&self.effort));
    }

    /// The name for the person.
    pub(crate) fn words(&self) -> String {
        if !self.name.is_empty() {
            return short(&self.name);
        }
        if !self.model.is_empty() {
            return short(&self.model);
        }
        if !self.program.is_empty() {
            return eva_programs::Agent::parse(&self.program)
                .map(|a| a.label().to_string())
                .unwrap_or_else(|| self.program.clone());
        }
        [&self.lane, &self.server, &self.provider]
            .into_iter()
            .find(|name| !name.is_empty())
            .map(|name| short(name))
            .unwrap_or_default()
    }

    /// What a saved chat needs in its header to open with this choice again. Never writes a project ID.
    pub(crate) fn session_header(&self, data: &Path) -> Option<(String, BTreeMap<String, String>)> {
        if !self.program.is_empty() {
            return Some(super::programs::session_header(self));
        }
        let mut settings = BTreeMap::new();
        if !self.lane.is_empty() {
            let lane = lanes(data).into_iter().find(|lane| lane.id == self.lane)?;
            let provider = match lane.kind.as_str() {
                "vertex" => Provider::Vertex,
                "codex" => Provider::ChatGpt,
                _ => Provider::Local,
            };
            let model = if self.model.is_empty() { &lane.reach.model } else { &self.model };
            settings.insert("lane".into(), lane.id.clone());
            if lane.kind == "openai" && !lane.reach.base_url.is_empty() {
                settings.insert("server".into(), lane.reach.base_url.clone());
            }
            if lane.kind == "vertex" && !lane.reach.location.is_empty() {
                settings.insert("location".into(), lane.reach.location.clone());
            }
            if lane.kind == "vertex" && crate::lane_uses_api_key(&lane) {
                settings.insert("sign_in".into(), crate::harness_cmd::BY_KEY.into());
            } else if lane.kind == "vertex" && crate::lane_credentials_file(&lane).is_some() {
                settings.insert("sign_in".into(), crate::harness_cmd::BY_SERVICE_ACCOUNT.into());
            }
            if !self.effort.is_empty() {
                settings.insert("thinking".into(), self.effort.clone());
            } else if !lane.reach.thinking_level.is_empty() || lane.kind == "vertex" {
                settings.insert("thinking".into(), "default".into());
            }
            return Some((crate::harness_cmd::encode_session_model(provider, model), settings));
        }
        if !self.has_place() {
            return None;
        }
        let provider = if !self.account.is_empty() {
            Provider::ChatGpt
        } else {
            Provider::parse(&self.provider).unwrap_or(Provider::Local)
        };
        for (key, value) in [
            ("server", &self.server),
            ("key_env", &self.key_env),
            ("account", &self.account),
            ("location", &self.location),
            ("thinking", &self.effort),
        ] {
            if !value.is_empty() {
                settings.insert(key.into(), value.clone());
            }
        }
        Some((crate::harness_cmd::encode_session_model(provider, &self.model), settings))
    }
}

/// `demo-32b` of `models/demo-32b.gguf`. An address stays as it is.
pub(crate) fn short(model: &str) -> String {
    if model.contains("://") {
        return model.into();
    }
    let name = model.trim_end_matches('/').rsplit(['/', '\\']).next().unwrap_or(model);
    name.strip_suffix(".gguf").unwrap_or(name).to_string()
}

/// How the model that answers is called everywhere: as its lane, or without its folder and ending.
pub(crate) fn called(lane: Option<&ConfiguredLane>, model: &str) -> String {
    let own = lane.filter(|lane| lane.reach.model.is_empty() || lane.reach.model == model).map(|lane| of_lane(lane).name);
    own.filter(|name| !name.is_empty()).unwrap_or_else(|| short(model))
}

fn of_lane(lane: &ConfiguredLane) -> Chosen {
    let own_name = !lane.label.is_empty() && lane.label != lane.id;
    Chosen {
        lane: lane.id.clone(),
        // One Vertex sign-in has several models, so a choice always says which one.
        model: if lane.kind == "vertex" { lane.reach.model.clone() } else { String::new() },
        name: if own_name || lane.reach.model.is_empty() { lane.label.clone() } else { short(&lane.reach.model) },
        effort: lane.reach.thinking_level.clone(),
        ..Chosen::default()
    }
}

/// The name that a model of a chat has here.
pub(crate) fn named(chosen: Chosen, data: &Path) -> Chosen {
    if !chosen.program.is_empty() {
        let name = if !chosen.name.is_empty() {
            chosen.name.clone()
        } else if !chosen.model.is_empty() {
            short(&chosen.model)
        } else {
            eva_programs::Agent::parse(&chosen.program)
                .map(|a| a.label().to_string())
                .unwrap_or_else(|| chosen.program.clone())
        };
        let cost = if chosen.cost.is_empty() {
            eva_programs::Agent::parse(&chosen.program).map(|a| a.price().to_string()).unwrap_or_default()
        } else {
            chosen.cost.clone()
        };
        return Chosen { name, cost, ..chosen };
    }
    let lane = lanes(data).into_iter().find(|lane| {
        !chosen.lane.is_empty()
            && lane.id == chosen.lane
            && (lane.reach.model.is_empty() || chosen.model.is_empty() || lane.reach.model == chosen.model)
    });
    let name = lane.map_or_else(|| short(&chosen.model), |lane| of_lane(&lane).name);
    Chosen { name, ..chosen }
}

/// Let new chats of this folder begin with this model.
pub(crate) fn keep(data: &Path, folder: &Path, chosen: &Chosen) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    super::last::keep(data, |last| last.chose(folder, chosen, now));
}

/// Behind words that shall only open the list with what they find, and take nothing by themselves.
pub(crate) const SHOW: &str = " *";

/// The model that answers in this folder now, when one is chosen.
pub(crate) fn answers_in(data: &Path, folder: &Path) -> Option<String> {
    let last = Last::of(std::fs::read_to_string(super::last::file(data)).ok().as_deref());
    let args = HarnessCommonArgs::default();
    at_start(data, folder, &last, &args).map(|(chosen, _)| chosen.words()).filter(|words| !words.is_empty())
}

/// Whether these words below the input name a model that answers.
pub(crate) fn answers(model: &str) -> bool {
    !model.is_empty() && model != NONE && !model.ends_with(DEAD)
}

/// Stands behind the name of a model that is gone.
pub(crate) const DEAD: &str = " cannot answer now";

/// Stands where the model would, below the input.
pub(crate) const NONE: &str = "No model yet · Ctrl+X chooses";

/// The models of the settings file, and behind them those that were saved in Models.
pub(crate) fn lanes(data: &Path) -> Vec<ConfiguredLane> {
    let mut lanes: Vec<_> = crate::terminal_lanes(data).unwrap_or_default().into_iter().filter(usable).collect();
    // The settings file can hold the same key under another name. Nobody opens the vault to compare.
    let has_key = lanes.iter().any(|lane| lane.kind == "vertex" && crate::lane_uses_api_key(lane));
    lanes.extend(super::google::saved(data).into_iter().filter(|lane| usable(lane) && !(has_key && crate::lane_uses_api_key(lane))));
    lanes.extend(super::accounts::saved(data).into_iter().filter(usable));
    crate::prefer_lasting_configured_google_lanes(&mut lanes);
    lanes
}

/// The model of a new conversation: the one that was asked for, the last one of this folder, the
/// terminal default, a configured provider, the first lane, then the last one used anywhere. A removed
/// terminal default opens the picker so a different account never silently takes over.
/// Nothing is asked over the network. The second value says that a key answers for a Google sign-in
/// that is gone, which nobody should have to notice alone.
pub(crate) fn at_start(data: &Path, folder: &Path, last: &Last, args: &HarnessCommonArgs) -> Option<(Chosen, bool)> {
    // The tests are not about whoever runs them.
    let signed_in = cfg!(test)
        || eva_router::cached_google_credentials(Some(&crate::base::home_dir()))
        || eva_model_vertex::RelayKeyTokenSource::from_env().is_ok_and(|key| key.is_some());
    at_start_with(data, folder, last, args, signed_in)
}

pub(crate) fn preset_choice(data: &Path, args: &HarnessCommonArgs) -> Result<Option<(Chosen, eva_helpers::presets::Preset)>, String> {
    let Some(preset) = eva_helpers::presets::selected(data, args.preset.as_deref())? else {
        return Ok(None);
    };
    let (lanes, _) = crate::harness_cmd::load_resume_lanes(data)?;
    let primary = crate::harness_cmd::preset_lane(&lanes, "primary", &preset.primary)?;
    if !args.no_workers {
        for id in preset.routes.values() { crate::harness_cmd::preset_lane(&lanes, "specialist", id)?; }
        if let Some(worker) = preset.worker_for(&preset.primary) {
            crate::harness_cmd::preset_lane(&lanes, "worker", worker)?;
        }
    }
    Ok(Some((of_lane(primary), preset)))
}

fn at_start_with(data: &Path, folder: &Path, last: &Last, args: &HarnessCommonArgs, signed_in: bool) -> Option<(Chosen, bool)> {
    let asked = Chosen::of_args(args);
    let lanes = lanes(data);
    // An older Eva kept only the lane of a Gemini model.
    let whole = |chosen: Chosen| match lanes.iter().find(|lane| lane.kind == "vertex" && lane.id == chosen.lane) {
        Some(lane) if chosen.model.is_empty() => Chosen { model: lane.reach.model.clone(), ..chosen },
        _ => chosen,
    };
    if let Some(asked) = asked.as_ref().filter(|asked| asked.has_place()) {
        return Some((whole(asked.clone()), false));
    }
    // A lane that was taken away is no place any more, and neither is an account that signed out.
    let (plans, own) = (super::accounts::plans(data), super::accounts::own_plans(data));
    let there = |chosen: &&Chosen| (chosen.lane.is_empty() || lanes.iter().any(|lane| lane.id == chosen.lane)) && !left(&plans, &own, chosen);
    let local = || lanes.iter()
        .find(|l| !l.reach.legacy_local && l.kind == "openai" && eva_harness::is_nearby(&l.reach.base_url))
        .map(of_lane);
    let settings = || {
        let set = crate::settings_cmd::load_settings_from_path(
            &data.join(crate::settings_cmd::SETTINGS_FILE_NAME), &SettingsOverrides::default(),
        ).ok()?;
        let vertex_ready =
            set.vertex_project.value.is_some() || lanes.iter().any(|lane| lane.kind == "vertex");
        let named = set.provider.source != ValueSource::Default
            && (set.provider.value != Provider::Vertex || vertex_ready);
        if named && set.provider.value == Provider::Local {
            return Some(local().unwrap_or_else(|| Chosen { provider: "local".into(), ..Chosen::default() }));
        }
        named.then(|| Chosen {
            provider: set.provider.value.as_str().into(),
            model: if set.provider.value == Provider::Vertex { set.vertex_model.value.unwrap_or_default() } else { String::new() },
            ..Chosen::default()
        })
    };
    // When both a lasting key/service account and a bare Google sign-in exist, the key or service
    // account goes first (and also takes over when a bare sign-in is gone or has run out).
    let moved = std::cell::Cell::new(false);
    let reached = |chosen: Chosen| -> Option<Chosen> {
        if !chosen.lane.is_empty() || chosen.provider != "vertex" || signed_in && !chosen.project.is_empty() {
            return Some(chosen);
        }
        let Some(choices) = crate::google_signin::key_retry_choices(data) else { return Some(chosen) };
        let Some(lane) = lanes.iter().find(|lane| {
            lane.kind == "vertex" && lane.key_spec.is_some() && !choices.off.contains(&lane.id)
                && (chosen.project.is_empty() || lane.reach.project_id.is_empty() || chosen.project == lane.reach.project_id)
        }) else { return Some(chosen) };
        let model = if chosen.model.is_empty() { &lane.reach.model } else { &chosen.model };
        if !signed_in {
            moved.set(true);
        }
        Some(Chosen { effort: chosen.effort.clone(), ..on_google(lane, model).chosen })
    };
    let saved = last.here(folder);
    let here = saved.filter(there).cloned().and_then(reached);
    // A vanished folder choice is not consent to use a hosted model, even
    // when it is now the Native default. A deliberate --preset still wins.
    if saved.is_some() && here.is_none() && args.preset.is_none() {
        let mut chosen = local()?;
        if let Some(asked) = asked {
            chosen.model = asked.model;
            chosen.name.clear();
        }
        if let Some(effort) = &args.thinking {
            chosen.effort.clone_from(effort);
        }
        return Some((chosen, false));
    }
    let preset = if asked.is_none() && (args.preset.is_some() || here.is_none()) {
        preset_choice(data, args).ok()?.map(|(chosen, _)| chosen)
    } else {
        None
    };
    let place = preset.or(here).or_else(|| match super::preference::read(data) {
            // A terminal choice is more specific than the provider shared with
            // non-interactive commands. A stale choice must never switch accounts.
            Ok(None) => settings().and_then(reached)
                .or_else(|| lanes.iter().find(|l| !l.reach.legacy_local).map(of_lane))
                .or_else(|| last.used().into_iter().filter(there)
                    .filter(|c| !lanes.iter().any(|l| l.reach.legacy_local && l.id == c.lane))
                    .cloned().find_map(reached)),
            Ok(Some(id)) => lanes.iter().find(|lane| lane.id == id).map(of_lane),
            Err(_) => None,
        })?;
    let chosen = whole(match asked {
        // Another model at the place that is used here.
        Some(asked) => Chosen { model: asked.model, name: String::new(), effort: asked.effort, cost: String::new(), ..place },
        None => Chosen { effort: args.thinking.clone().unwrap_or(place.effort), ..place },
    });
    Some((chosen, moved.get()))
}

fn switched_from_google_signin(chosen: &Chosen, how: &str) -> String {
    format!("The Google sign-in that was chosen here is not on this computer any more. {} answers with your {how} now. /model changes it.", chosen.words())
}

/// What the person reads when the second value of [`at_start`] is true.
#[cfg(test)]
pub(crate) fn by_key_now(chosen: &Chosen) -> String {
    switched_from_google_signin(chosen, "API key")
}

/// Accurate notice when `at_start` switches from a missing Google sign-in to a key or service account.
pub(crate) fn by_lasting_now(data: &Path, chosen: &Chosen) -> String {
    let is_sa = !chosen.lane.is_empty()
        && lanes(data).iter().any(|l| l.id == chosen.lane && crate::lane_credentials_file(l).is_some());
    switched_from_google_signin(chosen, if is_sa { "service account" } else { "API key" })
}

fn google_signin_state_path(data: &Path) -> PathBuf {
    data.join("terminal").join("google-signin-expired")
}

fn google_signin_state(data: &Path) -> Option<String> {
    std::fs::read_to_string(google_signin_state_path(data)).ok().map(|s| s.trim().to_string())
}

/// Whether Eva previously recorded a proven personal Google sign-in expiration that has not yet
/// been declined or cleared.
pub(crate) fn google_signin_expired_unoffered(data: &Path) -> bool {
    google_signin_state(data).as_deref() == Some("expired")
}

/// Record that Eva actually reported an expired personal Google sign-in (stores only `"expired"`,
/// never paths, project IDs, or key material). Preserves `"declined"` so repeated checks or failed
/// turns do not re-arm the first-screen prompt.
pub(crate) fn note_google_signin_expired(data: &Path) {
    if !matches!(google_signin_state(data).as_deref(), Some("expired" | "declined")) {
        let _ = crate::lanes_cmd::write_file_atomic(&google_signin_state_path(data), "expired\n");
    }
}

/// Record that the user declined or dismissed the `GOOGLE_APPLICATION_CREDENTIALS` offer for the
/// current expiration so the first screen will not ask repeatedly.
pub(crate) fn mark_google_signin_offer_declined(data: &Path) {
    let _ = crate::lanes_cmd::write_file_atomic(&google_signin_state_path(data), "declined\n");
}

/// Clear any recorded personal Google sign-in expiration once sign-in works again or a durable
/// choice is saved.
pub(crate) fn clear_google_signin_expired(data: &Path) {
    let _ = std::fs::remove_file(google_signin_state_path(data));
}

/// Whether `chosen` relies on bare personal Google sign-in rather than a lasting Vertex key/SA or
/// another provider/server.
pub(crate) fn uses_personal_google_signin(data: &Path, chosen: &Chosen) -> bool {
    if !chosen.lane.is_empty() {
        return lanes(data).iter().any(|l| l.id == chosen.lane && l.kind == "vertex" && l.key_spec.is_none());
    }
    chosen.provider == "vertex" && chosen.server.is_empty() && chosen.account.is_empty()
}

/// Whether the first screen should offer `GOOGLE_APPLICATION_CREDENTIALS` once without running
/// `gcloud` or any subprocess.
pub(crate) fn should_offer_env_service_account_at_start(
    data: &Path,
    chosen: Option<&Chosen>,
    env_path: Option<&str>,
    home: &Path,
) -> bool {
    google_signin_expired_unoffered(data)
        && (cfg!(test) || !eva_model_vertex::RelayKeyTokenSource::from_env().is_ok_and(|key| key.is_some()))
        && chosen.is_none_or(|c| uses_personal_google_signin(data, c))
        && crate::lanes_cmd::env_service_account_offer(data, env_path, home).is_some()
}

use eva_endpoints::{can_offer_nitro as is_valid_nitro_base, is_canonical_openrouter as is_openrouter, nitro_base, NITRO_SUFFIX};

const NITRO_PRICE: &str = "may cost more";
const NITRO_DETAIL: &str = "Nitro gives faster providers priority and may cost more.";

fn is_openrouter_nitro(address: &str, model: &str) -> bool {
    is_openrouter(address) && nitro_base(model).is_some()
}

/// Whether an exact listed OpenRouter model explicitly reports `$0` prompt and `$0` output.
/// Callers must check exact membership in `listed_models` first so `model_facts` never falls back.
fn is_listed_free_only(base: &str) -> bool {
    eva_turns::model_facts(OPENROUTER.address, base).is_some_and(|facts| {
        matches!((facts.input_price, facts.output_price), (Some(i), Some(o)) if i <= 0.0 && o <= 0.0)
    })
}

fn query_mentions_nitro(find: &str) -> bool {
    find.to_ascii_lowercase().contains("nitro")
}

/// Redacted credential identity so distinct accounts at the same server stay separate without
/// holding or comparing secret material.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Credential {
    #[default]
    None,
    EnvVar(String),
    Vault(String),
    KeyFile(String),
    CredentialsFile(String),
    Lane(String),
}

impl Credential {
    fn of_lane(lane: &ConfiguredLane) -> Self {
        match lane.key_spec.as_ref().map(|spec| &spec.source) {
            Some(LaneKeySource::EnvVar(name)) if !name.is_empty() => Self::EnvVar(name.clone()),
            Some(LaneKeySource::Vault(slot)) if !slot.is_empty() => Self::Vault(slot.clone()),
            Some(LaneKeySource::KeyFile(path)) if !path.is_empty() => Self::KeyFile(path.clone()),
            Some(LaneKeySource::CredentialsFile(path)) if !path.is_empty() => Self::CredentialsFile(path.clone()),
            Some(_) => Self::Lane(lane.id.clone()),
            None if !lane.reach.inline_key.is_empty() => Self::Lane(lane.id.clone()),
            None => Self::None,
        }
    }

    fn of_chosen(chosen: &Chosen) -> Self {
        if !chosen.key_env.is_empty() {
            Self::EnvVar(chosen.key_env.clone())
        } else if !chosen.lane.is_empty() {
            Self::Lane(chosen.lane.clone())
        } else {
            Self::None
        }
    }
}

/// One model in the list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Offer {
    pub(crate) chosen: Chosen,
    pub(crate) place: String,
    pub(crate) price: String,
    /// One dim row shown directly below this row only while it is chosen (e.g. plan worth).
    pub(crate) detail: String,
    pub(crate) room: String,
    pub(crate) note: String,
    pub(crate) levels: Vec<String>,
    /// The real effort level used when `chosen.effort` is empty, if known (e.g. `"medium"`).
    pub(crate) default_level: String,
    pub(crate) blocked: String,
    /// The model ID of a configured lane when `chosen.model` stays empty so the lane's own model runs.
    model: String,
    /// The server address of a configured lane when `chosen.server` stays empty so the lane runs by ID.
    server: String,
    /// Redacted credential identity so different accounts at the same server do not collapse.
    credential: Credential,
    /// Eligible to derive a temporary `:nitro` offer (came from OpenRouter listed models or lane config).
    nitro_eligible: bool,
    /// It is only known that something is there. Its models are asked for when it is taken.
    unopened: bool,
    /// The list of the service names it. Typing finds it, so that hundreds do not fill the list.
    pub(crate) rare: bool,
    /// Other words that find it.
    pub(crate) also: String,
    /// It opens the sign-in.
    sign_in: bool,
}

impl Offer {
    fn model_id(&self) -> &str {
        if self.chosen.model.is_empty() { &self.model } else { &self.chosen.model }
    }

    fn server_url(&self) -> &str {
        if self.chosen.server.is_empty() { &self.server } else { &self.chosen.server }
    }

    /// Whether two entries reach the same model on the same server with the same credential, even
    /// when one is a configured lane and the other was discovered by scanning.
    fn same_as(&self, other: &Self, match_empty_model: bool) -> bool {
        if self.chosen.same(&other.chosen) {
            return true;
        }
        let (a, b) = (self.server_url(), other.server_url());
        if a.is_empty() || b.is_empty() || !same_server(a, b) {
            return false;
        }
        if self.credential != other.credential {
            return false;
        }
        let (ma, mb) = (self.model_id(), other.model_id());
        ma == mb
            || (!ma.is_empty() && !mb.is_empty() && eva_harness::is_nearby(a) && short(ma).eq_ignore_ascii_case(&short(mb)))
            || (match_empty_model && (ma.is_empty() || mb.is_empty()))
    }

    pub(crate) fn of_program(
        mut chosen: Chosen,
        place: String,
        price: String,
        room: String,
        efforts: Vec<String>,
        default_effort: String,
        also: String,
    ) -> Self {
        if chosen.effort.is_empty() {
            chosen.effort = eva_turns::preferred_effort(&efforts).into();
        }
        let known_default = !default_effort.is_empty() && efforts.iter().any(|e| e == &default_effort);
        let levels = if efforts.is_empty() {
            Vec::new()
        } else if known_default {
            efforts
        } else {
            let mut out = vec![OWN.to_string()];
            out.extend(efforts);
            out.dedup();
            out
        };
        Self {
            chosen,
            place,
            price,
            room,
            levels,
            default_level: if known_default { default_effort } else { String::new() },
            also,
            ..Self::default()
        }
    }

    pub(crate) fn row(&self) -> Row {
        let fallback = if !self.default_level.is_empty() && self.levels.iter().any(|l| l == &self.default_level) {
            self.default_level.as_str()
        } else {
            OWN
        };
        let wanted = if self.chosen.effort.is_empty() {
            fallback
        } else if self.levels.iter().any(|level| level == &self.chosen.effort) {
            self.chosen.effort.as_str()
        } else {
            let offered: Vec<&'static str> = eva_router::EFFORT_LEVELS
                .into_iter()
                .filter(|level| self.levels.iter().any(|has| has == level))
                .collect();
            let clamped = eva_router::clamp_effort(&offered, &self.chosen.effort);
            if clamped.is_empty() { fallback } else { clamped }
        };
        let level = self.levels.iter().position(|level| level == wanted).unwrap_or(0);
        Row {
            levels: self.levels.clone(),
            level,
            blocked: self.blocked.clone(),
            also: self.also.clone(),
            rare: self.rare,
            detail: self.detail.clone(),
            ..Row::new(&[&self.chosen.words(), &self.place, "", &self.price, &self.room, &self.note])
        }
    }

    pub(crate) fn facts(mut self, lane: &Lane) -> Self {
        // Only a computer near this one is surely without a price. Any other server may have one.
        let nearby = matches!(&lane.kind, LaneKind::OpenAi { base_url, .. } if eva_harness::is_nearby(base_url)) && eva_turns::on_own_server(lane);
        let model = lane_model_name(lane, &self.chosen.model);
        let nitro = matches!(&lane.kind, LaneKind::OpenAi { .. }) && is_openrouter_nitro(lane.kind.service_url(), model);
        let own = eva_turns::own_level(lane, model);
        let offered = levels_of(lane, model);
        let preferred = eva_turns::preferred_effort(offered.as_deref().unwrap_or_default());
        let (levels, default_level) = list_levels_with(offered, &own);
        self.levels = levels;
        // Show the implicit level without turning it into a flag. The turn
        // still checks the server and honors settings.toml or a saved level.
        self.default_level = if self.chosen.effort.is_empty() && !preferred.is_empty() { preferred.into() } else { default_level };
        if self.room.is_empty() {
            if let Some(ctx) = known_room(lane, model) {
                self.room = format!("room {}", eva_tui::count(ctx));
            }
        }
        if nitro {
            if self.price.is_empty() {
                self.price = NITRO_PRICE.into();
            }
            if self.detail.is_empty() {
                self.detail = NITRO_DETAIL.into();
            }
            return self;
        }
        let is_plan = matches!(lane.kind, LaneKind::Codex { .. } | LaneKind::ChatGpt { .. } | LaneKind::Cli { .. });
        if self.price.is_empty() {
            self.price = match (is_plan, eva_turns::lane_price(lane)) {
                (true, _) => "your plan".into(),
                (false, Some((read, written))) if read + written > 0.0 => format!("${read:.2} in, ${written:.2} out"),
                (false, Some(_)) => "free".into(),
                _ if nearby => "free".into(),
                _ => String::new(),
            };
        }
        if is_plan && self.detail.is_empty() {
            if let Some(price) = eva_turns::prices::lane_model_price(lane) {
                self.detail = format!("your plan · worth {}", price.per_million_words());
            }
        }
        self
    }
}

/// The model's own level.
pub(crate) const OWN: &str = "default";

/// A name with a level behind it: `carbon high`.
pub(crate) fn with_level(words: &str) -> Option<(&str, &'static str)> {
    let (name, level) = words.trim().rsplit_once(char::is_whitespace)?;
    let level = std::iter::once(OWN).chain(eva_router::EFFORT_LEVELS).find(|one| one.eq_ignore_ascii_case(level))?;
    Some((name.trim(), level))
}

/// A saved "default" is an explicit choice of the model's own level.
pub(crate) fn clean_effort(raw: &str) -> String {
    let level = raw.trim().to_ascii_lowercase();
    if matches!(level.as_str(), "auto" | OWN) {
        OWN.into()
    } else if eva_router::EFFORT_LEVELS.contains(&level.as_str()) {
        level
    } else {
        String::new()
    }
}

/// The thinking levels `chosen` is known to take before a connection is open. `None` when a local
/// server has not said which levels it takes.
pub(crate) fn offered_levels(data: &Path, chosen: &Chosen) -> Option<Vec<&'static str>> {
    if !chosen.program.is_empty() {
        let agent = eva_programs::Agent::parse(&chosen.program)?;
        if let Some(cached) = cached_program_model(data, agent, &chosen.model) {
            let levels: Vec<&'static str> = eva_router::EFFORT_LEVELS
                .into_iter()
                .filter(|lvl| cached.efforts.iter().any(|e| e == lvl))
                .collect();
            return Some(levels);
        }
        if !agent.supports_effort() {
            return Some(Vec::new());
        }
        return Some(eva_router::EFFORT_LEVELS.to_vec());
    }
    let lane = if !chosen.lane.is_empty() {
        let configured = lanes(data).into_iter().find(|lane| lane.id == chosen.lane)?;
        let model = if chosen.model.is_empty() { configured.reach.model } else { chosen.model.clone() };
        match configured.kind.as_str() {
            "vertex" => as_lane(LaneKind::Vertex { project_id: configured.reach.project_id, location: configured.reach.location, model, fast_model: String::new(), api_key: None, credentials_file: None }),
            "codex" => as_lane(LaneKind::Codex { bin: configured.reach.bin, home: String::new(), model }),
            _ => server_lane(&configured.reach.base_url, &model),
        }
    } else if chosen.provider == "vertex" && !chosen.model.is_empty() {
        as_lane(LaneKind::Vertex { project_id: chosen.project.clone(), location: chosen.location.clone(), model: chosen.model.clone(), fast_model: String::new(), api_key: None, credentials_file: None })
    } else if !chosen.server.is_empty() {
        server_lane(&chosen.server, &chosen.model)
    } else if let Some(account) = eva_turns::plan::id(&chosen.account) {
        as_lane(LaneKind::ChatGpt { folder: String::new(), account: account.into(), model: chosen.model.clone() })
    } else if !chosen.account.is_empty() || chosen.provider == "chatgpt" {
        as_lane(LaneKind::Codex { bin: String::new(), home: String::new(), model: chosen.model.clone() })
    } else {
        return None;
    };
    levels_of(&lane, &chosen.model)
}

/// The thinking levels `lane` is known to take, weakest first. `None` when a local server did not
/// say which levels it takes. One source for `/effort`, the model list and the status line.
pub(crate) fn levels_of(lane: &Lane, model: &str) -> Option<Vec<&'static str>> {
    if eva_turns::on_own_server(lane) {
        let name = if model.is_empty() {
            match &lane.kind {
                LaneKind::OpenAi { model, .. } => model.as_str(),
                _ => "",
            }
        } else {
            model
        };
        eva_turns::offered_levels(&eva_turns::known_thinking(lane.kind.service_url(), name))
    } else {
        Some(eva_turns::lane_levels(lane))
    }
}

fn lane_model_name<'a>(lane: &'a Lane, override_model: &'a str) -> &'a str {
    if !override_model.is_empty() {
        return override_model;
    }
    match &lane.kind {
        LaneKind::OpenAi { model, .. }
        | LaneKind::Vertex { model, .. }
        | LaneKind::Codex { model, .. }
        | LaneKind::ChatGpt { model, .. } => model.as_str(),
        LaneKind::Cli { .. } => "",
    }
}

fn known_room(lane: &Lane, model: &str) -> Option<u64> {
    let from_facts = match &lane.kind {
        LaneKind::Codex { .. } => eva_turns::model_facts(eva_turns::CHATGPT, model).and_then(|f| f.context),
        LaneKind::ChatGpt { account, .. } => eva_turns::model_facts(&eva_turns::plan::place(account), model).and_then(|f| f.context),
        LaneKind::OpenAi { .. } if !eva_turns::on_own_server(lane) => {
            eva_turns::model_facts(lane.kind.service_url(), model).and_then(|f| f.context)
        }
        _ => None,
    };
    from_facts.or_else(|| {
        if eva_turns::on_own_server(lane) {
            None
        } else {
            eva_turns::usual_context(model).map(|c| c as u64)
        }
    })
}

/// The levels a person can choose in the list for `lane`: when the model's real default level is
/// known (such as `"medium"`), show that level directly instead of `"default"`.
fn list_levels_with(offered: Option<Vec<&'static str>>, own: &str) -> (Vec<String>, String) {
    let levels = offered.unwrap_or_else(|| eva_router::EFFORT_LEVELS.to_vec());
    if levels.is_empty() {
        return (Vec::new(), String::new());
    }
    let known = !own.is_empty() && levels.contains(&own);
    if known {
        return (levels.into_iter().map(str::to_string).collect(), own.to_string());
    }
    let mut out: Vec<String> = std::iter::once(OWN).chain(levels).map(str::to_string).collect();
    out.dedup();
    (out, String::new())
}

/// Where an address is, in the words of a person.
fn whereabouts(address: &str) -> String {
    let host = address.split("://").last().unwrap_or(address).split('/').next().unwrap_or("");
    let name = host.rsplit_once(':').map_or(host, |(name, port)| if port.bytes().all(|b| b.is_ascii_digit()) { name } else { host });
    match name {
        "localhost" | "127.0.0.1" | "[::1]" => "this computer".into(),
        name => name.into(),
    }
}

/// Whether a lane's own label already names a place (for example "Demo on gpu-box").
pub(crate) fn names_a_place(label: &str) -> bool {
    let words: Vec<&str> = label
        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
        .filter(|word| !word.is_empty())
        .collect();
    words.iter().enumerate().any(|(i, word)| {
        i > 0
            && i + 1 < words.len()
            && matches!(word.to_ascii_lowercase().as_str(), "on" | "at" | "in" | "via" | "from")
    })
}

/// Where a configured server runs. Do not claim "this computer" for a lane whose label already
/// names a place (such as a server reached through a forwarded loopback port); show its address.
fn lane_place(label: &str, address: &str) -> String {
    let place = whereabouts(address);
    if place == "this computer" && names_a_place(label) {
        address.split("://").last().unwrap_or(address).split('/').next().unwrap_or(address).into()
    } else {
        place
    }
}

/// Treat loopback spellings and a trailing /v1 as aliases. When the address
/// also selects an account or a route, only the exact address is a match.
/// Use this for equality only. Never display or save the result.
pub(crate) fn normalized_server(raw: &str) -> String {
    let raw = raw.trim();
    if raw.contains(['?', '#', '@']) {
        return raw.to_owned();
    }
    let base = raw.trim_end_matches('/');
    let base = base.strip_suffix("/v1").unwrap_or(base).trim_end_matches('/');
    let (scheme, rest) = base.split_once("://").unwrap_or(("http", base));
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host_port = authority.to_ascii_lowercase();
    let norm_hp = match host_port.strip_prefix("localhost").or_else(|| host_port.strip_prefix("[::1]")) {
        Some(tail) if tail.is_empty() || tail.starts_with(':') => format!("127.0.0.1{tail}"),
        _ => host_port,
    };
    format!("{}://{norm_hp}/{}", scheme.to_ascii_lowercase(), path.trim_end_matches('/'))
}

/// Whether two OpenAI-compatible server addresses point to the same host and port.
fn same_server(a: &str, b: &str) -> bool {
    normalized_server(a) == normalized_server(b)
}

fn as_lane(kind: LaneKind) -> Lane {
    Lane { id: String::new(), label: String::new(), enabled: true, kind, limits: LaneLimits::default(), purposes: Vec::new(), read_only: false }
}

pub(crate) fn server_lane(base: &str, model: &str) -> Lane {
    as_lane(LaneKind::OpenAi { base_url: base.into(), model: model.into(), api_key: String::new(), service: String::new() })
}

pub(crate) fn configured(lane: &ConfiguredLane) -> Offer {
    let mut chosen = of_lane(lane);
    let reach = &lane.reach;
    let (kind, place) = match lane.kind.as_str() {
        "vertex" => return on_google(lane, &reach.model),
        "codex" => (LaneKind::Codex { bin: reach.bin.clone(), home: String::new(), model: reach.model.clone() }, "through Codex".into()),
        _ => {
            let also = offer_also(&reach.base_url, &reach.model, &lane.id, "");
            return Offer {
                place: lane_place(&lane.label, &reach.base_url),
                also,
                chosen,
                model: reach.model.clone(),
                server: reach.base_url.clone(),
                credential: Credential::of_lane(lane),
                nitro_eligible: is_openrouter(&reach.base_url),
                ..Offer::default()
            }
            .facts(&server_lane(&reach.base_url, &reach.model));
        }
    };
    chosen.model.clear();
    Offer { chosen, place, model: reach.model.clone(), ..Offer::default() }.facts(&as_lane(kind))
}

#[cfg(feature = "full")]
/// What Eva calls `lane:ID`, or `lane:ID/MODEL` for another Gemini model with the same sign-in.
pub(crate) fn of_selector(lanes: &[ConfiguredLane], id: &str) -> Option<Offer> {
    let named = |id: &str| lanes.iter().find(|lane| lane.id == id);
    named(id).map(configured).or_else(|| {
        let (lane, model) = id.rsplit_once('/')?;
        let lane = named(lane).filter(|lane| lane.kind == "vertex" && eva_model_vertex::GEMINI_CHOICES.contains(&model))?;
        Some(on_google(lane, model))
    })
}

/// A Gemini model with the sign-in of `lane`. It can be another one than the lane names.
fn on_google(lane: &ConfiguredLane, model: &str) -> Offer {
    let (own, reach, keyed) = (of_lane(lane), &lane.reach, crate::lane_uses_api_key(lane));
    let chosen = if model == own.model { own } else { Chosen { model: model.into(), name: short(model), ..own } };
    let place = if keyed {
        "Vertex AI, API key"
    } else if crate::lane_credentials_file(lane).is_some() {
        "Vertex AI, service account"
    } else {
        "Vertex AI"
    };
    let kind = google(&reach.project_id, &reach.location, model, keyed);
    let mut offer = Offer { chosen, place: place.into(), model: reach.model.clone(), ..Offer::default() }.facts(&as_lane(kind));
    // The level of the lane, as near as this model has it.
    if !offer.chosen.effort.is_empty() && offer.chosen.effort != OWN {
        offer.chosen.effort = eva_router::clamp_effort(eva_router::gemini_effort_levels(model), &offer.chosen.effort).into();
    }
    offer
}

fn google(project: &str, location: &str, model: &str, keyed: bool) -> LaneKind {
    LaneKind::Vertex { project_id: project.into(), location: location.into(), model: model.into(), fast_model: String::new(), api_key: keyed.then(ApiKey::default), credentials_file: None }
}

/// The Google Cloud project that the environment names, for a sign-in or a service account that
/// Google's own programs use as well.
pub(crate) fn project_of_environment() -> Option<String> {
    std::env::var("GOOGLE_CLOUD_PROJECT").ok().map(|project| project.trim().to_string()).filter(|project| !project.is_empty())
}

/// The Google Cloud sign-in of this computer without a lane: its project and its region. The
/// project is the one in settings.toml, or the one of the environment when there are credentials.
fn google_sign_in() -> Option<(String, String)> {
    // The tests are not about whoever runs them.
    if cfg!(test) {
        return None;
    }
    let set = load_settings(&SettingsOverrides::default()).ok()?;
    let project = set.vertex_project.value.or_else(|| project_of_environment().filter(|_| eva_router::cached_google_credentials(Some(&crate::base::home_dir()))))?;
    Some((project, set.vertex_location.value))
}

/// Services whose key a person may have in the environment, with their address.
const KEYS: [(&str, &str, &str); 2] = [
    ("OPENAI_API_KEY", "OpenAI", "https://api.openai.com/v1"),
    ("OPENROUTER_API_KEY", "OpenRouter", "https://openrouter.ai/api/v1"),
];

/// Everything that is known without asking anybody.
fn known(data: &Path, last: &Last, now: Option<&Chosen>) -> Vec<Offer> {
    eva_turns::keep_facts_in(data);
    known_with(data, last, now, google_sign_in())
}

fn known_with(data: &Path, last: &Last, now: Option<&Chosen>, sign_in: Option<(String, String)>) -> Vec<Offer> {
    known_with_agents(data, last, now, sign_in, &crate::program_lookup::find_agent)
}

fn known_with_agents(
    data: &Path,
    last: &Last,
    now: Option<&Chosen>,
    sign_in: Option<(String, String)>,
    find_agent: &dyn Fn(&str) -> Option<std::path::PathBuf>,
) -> Vec<Offer> {
    let lanes = lanes(data);
    let (plans, own) = (super::accounts::plans(data), super::accounts::own_plans(data));
    let mut offers: Vec<Offer> = Vec::new();
    let mut add = |offer: Offer| {
        if let Some(there) = offers.iter_mut().find(|there| there.same_as(&offer, false)) {
            there.nitro_eligible |= offer.nitro_eligible;
        } else {
            offers.push(offer);
        }
    };
    for (n, used) in now.into_iter().chain(last.used()).enumerate() {
        if left(&plans, &own, used) {
            continue;
        }
        let note = if n == 0 && now.is_some() { "in use" } else if n < 2 { "last used" } else { "" };
        if !used.program.is_empty() {
            let agent = eva_programs::Agent::parse(&used.program);
            let cached = agent.and_then(|a| cached_program_model(data, a, &used.model));
            let place = agent.map(|a| a.label().to_string()).unwrap_or_else(|| used.program.clone());
            let price = if !used.cost.is_empty() {
                used.cost.clone()
            } else {
                agent.map(|a| a.price().to_string()).unwrap_or_default()
            };
            let also = agent.map(|a| format!("{} {} {}", a.id(), a.binary(), a.aliases())).unwrap_or_default();
            let room = cached
                .as_ref()
                .and_then(|m| m.context)
                .or_else(|| {
                    cached
                        .as_ref()
                        .filter(|m| !m.resolved.is_empty())
                        .and_then(|m| eva_turns::usual_context(&m.resolved).map(|c| c as u64))
                })
                .or_else(|| eva_turns::usual_context(&used.model).map(|c| c as u64))
                .or_else(|| eva_turns::usual_context(&used.name).map(|c| c as u64))
                .map(|c| format!("room {}", eva_tui::count(c)))
                .unwrap_or_default();
            let (efforts, default_effort) = match cached {
                Some(m) => (m.efforts, m.default_effort),
                None if agent.is_some_and(eva_programs::Agent::supports_effort) => (
                    eva_router::EFFORT_LEVELS.iter().map(|s| (*s).to_string()).collect(),
                    String::new(),
                ),
                None => (Vec::new(), String::new()),
            };
            let mut offer = Offer::of_program(
                used.clone(),
                place,
                price,
                room,
                efforts,
                default_effort,
                also,
            );
            offer.note = note.into();
            add(offer);
            continue;
        }
        if used.lane.is_empty() {
            let place = match (used.server.as_str(), used.provider.as_str()) {
                ("", "vertex") => "Vertex AI".into(),
                ("", _) if used.model.is_empty() && !is_own(&used.account) => "through Codex".into(),
                ("", _) => place_of_plan(&plans, &own, &used.account),
                (server, _) => lane_place(&used.name, server),
            };
            let also = if used.server.is_empty() {
                String::new()
            } else {
                offer_also(&used.server, &used.model, "", &used.key_env)
            };
            let mut offer = Offer {
                chosen: used.clone(),
                place,
                note: note.into(),
                price: used.cost.clone(),
                also,
                credential: Credential::of_chosen(used),
                ..Offer::default()
            };
            if used.provider == "vertex" {
                // A saved chat does not say which project it had.
                if let Some((project, _)) = sign_in.as_ref().filter(|_| used.project.is_empty()) {
                    offer.chosen.project.clone_from(project);
                }
                if used.location.is_empty() {
                    offer.chosen.location = "global".into();
                }
                let kind = google(&offer.chosen.project, &offer.chosen.location, &used.model, false);
                add(offer.facts(&as_lane(kind)));
                continue;
            }
            add(if used.server.is_empty() { offer } else { offer.facts(&server_lane(&used.server, &used.model)) });
        } else if let Some(lane) = lanes.iter().find(|lane| lane.id == used.lane) {
            let mut offer = configured(lane);
            if lane.kind == "vertex" && !used.model.is_empty() {
                offer = on_google(lane, &used.model);
            } else if !used.model.is_empty() && used.model != lane.reach.model {
                let name = if used.name.is_empty() { short(&used.model) } else { used.name.clone() };
                (offer.chosen.name, offer.chosen.model) = (name, used.model.clone());
                if lane.kind == "openai" {
                    offer.price.clear();
                    offer.room.clear();
                    offer.detail.clear();
                    offer.also = offer_also(&lane.reach.base_url, &used.model, &lane.id, "");
                    offer.nitro_eligible = false;
                    offer = offer.facts(&server_lane(&lane.reach.base_url, &used.model));
                }
            }
            offer.chosen.effort.clone_from(&used.effort);
            add(Offer { note: note.into(), ..offer });
        }
    }
    lanes.iter().map(configured).for_each(&mut add);
    of_services(&lanes).into_iter().for_each(&mut add);
    // One key, or one sign-in, is enough for all of these. Compare `LaneKeySource` directly so
    // distinct redacted key/service-account files stay separate without formatting file paths.
    let same_google_account = |a: &ConfiguredLane, b: &ConfiguredLane| {
        let loc = |l: &ConfiguredLane| l.reach.location.replace("global", "");
        match (&a.key_spec, &b.key_spec) {
            (Some(ka), Some(kb)) => {
                ka.source == kb.source && a.reach.project_id == b.reach.project_id && loc(a) == loc(b)
            }
            (None, None) => a.reach.project_id == b.reach.project_id && loc(a) == loc(b),
            _ => false,
        }
    };
    let mut google_lanes: Vec<&ConfiguredLane> = Vec::new();
    for lane in lanes.iter().filter(|lane| lane.kind == "vertex") {
        if !google_lanes.iter().any(|there| same_google_account(there, lane)) {
            google_lanes.push(lane);
        }
    }
    for lane in &google_lanes {
        for model in eva_model_vertex::GEMINI_CHOICES {
            // Another lane with this sign-in can have it already, under its own name.
            if !lanes.iter().any(|there| there.kind == "vertex" && same_google_account(there, lane) && there.reach.model == model) {
                add(on_google(lane, model));
            }
        }
    }
    if let Some((project, location)) = sign_in.filter(|(project, _)| !google_lanes.iter().any(|lane| lane.key_spec.is_none() && lane.reach.project_id == *project)) {
        for model in eva_model_vertex::GEMINI_CHOICES {
            let kind = google(&project, &location, model, false);
            let chosen = Chosen { provider: "vertex".into(), project: project.clone(), location: location.clone(), model: model.into(), name: model.into(), ..Chosen::default() };
            add(Offer { chosen, place: "Vertex AI".into(), ..Offer::default() }.facts(&as_lane(kind)));
        }
    }
    if find_agent("codex").is_some() {
        let chosen = Chosen { account: PLAN.into(), name: "ChatGPT plan".into(), ..Chosen::default() };
        if !lanes.iter().any(|lane| lane.kind == "codex") {
            add(Offer { chosen, place: "through Codex".into(), price: "your plan".into(), ..Offer::default() });
        }
        for (id, label) in &plans {
            let chosen = Chosen { account: id.clone(), name: format!("ChatGPT plan, {label}"), ..Chosen::default() };
            add(Offer { chosen, place: "through Codex".into(), price: "your plan".into(), ..Offer::default() });
        }
    }
    for (id, label) in &own {
        let chosen = Chosen { account: id.clone(), name: format!("ChatGPT plan, {label}"), ..Chosen::default() };
        add(Offer { chosen, place: OWN_SIGN_IN.into(), price: "your plan".into(), ..Offer::default() });
    }
    super::programs::cached_offers_with(data, |agent| find_agent(agent.binary())).into_iter().for_each(&mut add);
    for (name, service, address) in KEYS {
        if eva_router::own_key(name).is_some_and(|key| !key.is_empty()) {
            let chosen = Chosen { server: address.into(), key_env: name.into(), name: service.into(), ..Chosen::default() };
            add(Offer {
                chosen,
                place: format!("a key in {name}"),
                price: "costs money".into(),
                credential: Credential::EnvVar(name.into()),
                unopened: true,
                ..Offer::default()
            });
        }
    }
    label_openrouter_accounts(&mut offers, &lanes);
    // An explicit setting wins over the initial suggestion in the list too.
    let path = data.join(crate::settings_cmd::SETTINGS_FILE_NAME);
    if let Ok(set) = crate::settings_cmd::load_settings_from_path(&path, &SettingsOverrides::default()) {
        for offer in offers.iter_mut().filter(|o| o.chosen.effort.is_empty()) {
            let vertex = offer.chosen.provider == "vertex" || lanes.iter().any(|l| l.kind == "vertex" && l.id == offer.chosen.lane);
            if vertex && set.vertex_thinking_level.source == ValueSource::SettingsFile {
                offer.chosen.effort = set.vertex_thinking_level.value.as_api_str().unwrap_or(OWN).into();
            } else if set.local_thinking_level.source == ValueSource::SettingsFile && !offer.server_url().is_empty()
                && eva_turns::on_own_server(&server_lane(offer.server_url(), offer.model_id()))
            {
                offer.chosen.effort.clone_from(&set.local_thinking_level.value);
            }
        }
    }
    offers
}

/// The other models of each service that has a key here. Distinct credentials at the same service
/// each keep their own offers.
fn of_services(lanes: &[ConfiguredLane]) -> Vec<Offer> {
    let mut done: Vec<(String, Credential)> = Vec::new();
    let mut offers = Vec::new();
    for lane in lanes.iter().filter(|lane| lane.kind == "openai" && lane.key_spec.is_some()) {
        let address = lane.reach.base_url.trim_end_matches('/');
        if eva_harness::is_nearby(address) {
            continue;
        }
        let credential = Credential::of_lane(lane);
        let key = (normalized_server(address), credential.clone());
        if done.contains(&key) {
            continue;
        }
        done.push(key);
        let openrouter = is_openrouter(address);
        for model in eva_turns::listed_models(address).into_iter().filter(|model| crate::login::key::can_answer(address, model)) {
            let room = eva_turns::model_facts(address, &model)
                .and_then(|facts| facts.context)
                .map(|room| format!("room {}", eva_tui::count(room.into())))
                .unwrap_or_default();
            let chosen = Chosen { name: short(&model), model: model.clone(), ..Chosen { effort: String::new(), ..of_lane(lane) } };
            offers.push(
                Offer {
                    chosen,
                    place: whereabouts(address),
                    room,
                    rare: true,
                    also: offer_also(address, &model, &lane.id, ""),
                    server: lane.reach.base_url.clone(),
                    credential: credential.clone(),
                    nitro_eligible: openrouter,
                    ..Offer::default()
                }
                .facts(&server_lane(address, &model)),
            );
        }
    }
    offers
}

fn join_also(parts: &[&str]) -> String {
    let mut out = String::new();
    for part in parts {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

fn offer_also(address: &str, model: &str, lane_id: &str, key_env: &str) -> String {
    let service = service_name(address);
    let full = if !model.is_empty() && model != short(model) { model } else { "" };
    join_also(&[&service, full, lane_id, key_env])
}

/// When multiple distinct OpenRouter credential sources exist, annotate their `place` column and
/// searchable `also` text with a unique account tag so the person can tell them apart.
fn label_openrouter_accounts(offers: &mut [Offer], lanes: &[ConfiguredLane]) {
    let mut distinct: Vec<Credential> = Vec::new();
    for offer in offers.iter().filter(|o| !o.unopened && !o.sign_in && is_openrouter(o.server_url())) {
        if !distinct.contains(&offer.credential) {
            distinct.push(offer.credential.clone());
        }
    }
    if distinct.len() <= 1 {
        return;
    }
    let primary_and_id = |cred: &Credential| -> (String, String) {
        if let Some(lane) = lanes
            .iter()
            .find(|l| l.kind == "openai" && is_openrouter(&l.reach.base_url) && Credential::of_lane(l) == *cred)
        {
            let named = lane
                .key_spec
                .as_ref()
                .map(|k| k.label.trim())
                .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("openrouter"))
                .or_else(|| {
                    let l = lane.label.trim();
                    (!l.is_empty() && !l.eq_ignore_ascii_case("openrouter")).then_some(l)
                })
                .unwrap_or(lane.id.as_str());
            return (named.to_string(), lane.id.clone());
        }
        match cred {
            Credential::EnvVar(name) => (name.clone(), name.clone()),
            Credential::Vault(slot) => (slot.clone(), slot.clone()),
            Credential::Lane(id) => (id.clone(), id.clone()),
            Credential::KeyFile(_) => ("key file".into(), "key-file".into()),
            Credential::CredentialsFile(_) => ("credentials".into(), "credentials".into()),
            Credential::None => ("no key".into(), "no-key".into()),
        }
    };
    let raw: Vec<(Credential, String, String)> = distinct
        .into_iter()
        .map(|cred| {
            let (primary, id) = primary_and_id(&cred);
            (cred, primary, id)
        })
        .collect();
    let tags: Vec<(Credential, String)> = raw
        .iter()
        .map(|(cred, primary, id)| {
            let collides = raw
                .iter()
                .filter(|(_, other, _)| other.eq_ignore_ascii_case(primary))
                .count()
                > 1;
            let tag = if collides && !primary.eq_ignore_ascii_case(id) {
                format!("{primary} ({id})")
            } else {
                primary.clone()
            };
            (cred.clone(), tag)
        })
        .collect();
    for offer in offers.iter_mut().filter(|o| !o.unopened && !o.sign_in && is_openrouter(o.server_url())) {
        let Some((_, tag)) = tags.iter().find(|(cred, _)| *cred == offer.credential) else { continue };
        offer.place = format!("{} · {tag}", whereabouts(offer.server_url()));
        if !offer.also.to_ascii_lowercase().contains(&tag.to_ascii_lowercase()) {
            offer.also = join_also(&[&offer.also, tag]);
        }
    }
}

/// Derive temporary OpenRouter `:nitro` offers when `find` explicitly asks for Nitro routing.
fn with_nitro_offers(base: &[Offer], find: &str) -> Vec<Offer> {
    if !query_mentions_nitro(find) {
        return base.to_vec();
    }
    let listed: HashSet<String> = eva_turns::listed_models(OPENROUTER.address).into_iter().collect();
    let mut extras = Vec::new();
    for offer in base {
        let Some(nitro) = nitro_offer_from(offer, &listed) else { continue };
        if !base.iter().any(|there| there.same_as(&nitro, false))
            && !extras.iter().any(|there: &Offer| there.same_as(&nitro, false))
        {
            extras.push(nitro);
        }
    }
    let mut out = base.to_vec();
    if !extras.is_empty() {
        add(&mut out, extras);
    }
    out
}

fn nitro_offer_from(base: &Offer, listed: &HashSet<String>) -> Option<Offer> {
    if !base.nitro_eligible
        || base.unopened
        || base.sign_in
        || !base.chosen.program.is_empty()
        || !base.chosen.account.is_empty()
    {
        return None;
    }
    let address = base.server_url();
    if !is_openrouter(address) {
        return None;
    }
    let base_id = base.model_id().trim();
    if !is_valid_nitro_base(base_id) {
        return None;
    }
    if listed.contains(base_id) && is_listed_free_only(base_id) {
        return None;
    }
    let nitro_id = format!("{base_id}{NITRO_SUFFIX}");
    let mut chosen = base.chosen.clone();
    chosen.model = nitro_id.clone();
    chosen.name = short(&nitro_id);
    chosen.cost.clear();
    let also = join_also(&[
        &offer_also(address, &nitro_id, &chosen.lane, &chosen.key_env),
        &base.place,
    ]);
    Some(
        Offer {
            chosen,
            place: base.place.clone(),
            room: base.room.clone(),
            rare: true,
            also,
            server: if base.chosen.server.is_empty() { base.server.clone() } else { String::new() },
            credential: base.credential.clone(),
            nitro_eligible: false,
            ..Offer::default()
        }
        .facts(&server_lane(address, &nitro_id)),
    )
}

fn has_key_prefix(word: &str) -> bool {
    const PREFIXES: [&str; 13] = [
        "sk-", "sk_", "gsk_", "xai-", "hf_", "AIza", "AQ.", "fw_", "csk-", "nvapi-", "rqsty-", "b10_", "tgp_",
    ];
    let word = word.trim();
    PREFIXES.iter().any(|prefix| word.starts_with(prefix))
}

/// Exempt only an exact validated model match in this picker from `looks_like_key`, while keeping
/// key-prefix detection and unknown-string masking intact.
fn is_exact_validated_model(offers: &[Offer], find: &str, filling: bool) -> bool {
    let query = find.trim();
    if query.is_empty() || has_key_prefix(query) {
        return false;
    }
    offers
        .iter()
        .take_while(|offer| !(filling && offer.unopened))
        .any(|offer| {
            if offer.unopened || offer.sign_in {
                return false;
            }
            let model = offer.model_id();
            !model.is_empty()
                && (model.eq_ignore_ascii_case(query) || short(model).eq_ignore_ascii_case(query))
        })
}

/// How the service at this address is called, for whoever types its name.
fn service_name(address: &str) -> String {
    eva_plugins::sign_ins::service_at(address).map(|service| service.name.to_string()).unwrap_or_default()
}

fn scan_servers(data: &Path) -> eva_endpoints::ScanResult {
    #[cfg(feature = "full")]
    {
        let mut result = eva_endpoints::scan(None);
        crate::serve_cmd::enrich_scan_with_managed_server(data, &mut result);
        result
    }
    #[cfg(not(feature = "full"))]
    {
        let _ = data;
        eva_endpoints::scan(None)
    }
}

fn of_server(base: &str, models: &[eva_endpoints::ModelInfo], like: &Chosen) -> Vec<Offer> {
    let openrouter = is_openrouter(base);
    let credential = Credential::of_chosen(like);
    models.iter().filter(|model| eva_endpoints::can_chat(&model.id)).map(|model| {
        let chosen = Chosen { server: base.into(), key_env: like.key_env.clone(), model: model.id.clone(), name: short(&model.id), ..Chosen::default() };
        let room = model.context.map(|room| format!("room {}", eva_tui::count(room))).unwrap_or_default();
        Offer {
            chosen,
            place: whereabouts(base),
            room,
            also: offer_also(base, &model.id, "", &like.key_env),
            credential: credential.clone(),
            nitro_eligible: openrouter,
            ..Offer::default()
        }
        .facts(&server_lane(base, &model.id))
    }).collect()
}

/// What `--account` calls the sign-in that Codex itself uses.
const PLAN: &str = "chatgpt";
const NOT_SIGNED_IN: &str = "Enter signs in";

const OWN_SIGN_IN: &str = "Eva's own sign-in";

/// Whether Eva herself is signed in to this account, without Codex.
fn is_own(account: &str) -> bool {
    eva_turns::plan::id(account).is_some()
}

/// Where the models of a ChatGPT account stand. One that Eva keeps apart has a name.
fn place_of_plan(plans: &[(String, String)], own: &[(String, String)], account: &str) -> String {
    if is_own(account) {
        return own.iter().find(|(id, _)| id == account).map_or_else(|| OWN_SIGN_IN.into(), |(_, label)| format!("{OWN_SIGN_IN}, {label}"));
    }
    plans.iter().find(|(id, _)| id == account).map_or_else(|| "ChatGPT plan".into(), |(_, label)| format!("ChatGPT plan, {label}"))
}

/// Whether this is a model of an account that Eva kept apart and that is signed out by now.
fn left(plans: &[(String, String)], own: &[(String, String)], chosen: &Chosen) -> bool {
    let apart = if is_own(&chosen.account) { own } else if chosen.account.starts_with("vp_") { plans } else { return false };
    !apart.iter().any(|(id, _)| *id == chosen.account)
}

/// Whether the account of this model is signed out, so that it cannot answer any more.
pub(crate) fn is_left(data: &Path, chosen: &Chosen) -> bool {
    if !chosen.program.is_empty() {
        if let Some(agent) = eva_programs::Agent::parse(&chosen.program) {
            let cache = eva_programs::probe::Cache::load(data);
            if cache.programs.get(agent.id()).is_some_and(|e| e.sign_in == eva_programs::probe::SignIn::No) {
                return true;
            }
        }
    }
    left(&super::accounts::plans(data), &super::accounts::own_plans(data), chosen)
}

fn cached_program_model(data: &Path, agent: eva_programs::Agent, model_id: &str) -> Option<eva_programs::ProgramModel> {
    let cache = eva_programs::probe::Cache::load(data);
    let entry = cache.programs.get(agent.id())?;
    entry.models.iter().find(|m| m.id == model_id).cloned()
}

/// The row for a ChatGPT plan whose models are not known yet.
fn is_plan(offer: &Offer) -> bool {
    !offer.chosen.account.is_empty() && offer.chosen.model.is_empty()
}

/// The models of the ChatGPT plan, the one first that Codex itself would take. `None` when nobody
/// is signed in there.
fn of_plan(account: &str, place: &str, models: Result<Vec<eva_turns::codex::ModelInfo>, eva_harness::HarnessError>) -> Option<Vec<Offer>> {
    let mut models = match models {
        Err(why) if eva_turns::codex::is_sign_in(&why) => return None,
        models => models.unwrap_or_default(),
    };
    eva_turns::learn_chatgpt_models(&models);
    models.sort_by_key(|model| !model.is_default);
    Some(models.into_iter().map(|model| {
        let kind = LaneKind::Codex { bin: String::new(), home: String::new(), model: model.id.clone() };
        let chosen = Chosen { account: account.into(), model: model.id, name: model.label, ..Chosen::default() };
        Offer { chosen, place: place.into(), ..Offer::default() }.facts(&as_lane(kind))
    }).collect())
}

/// The same for an account that Eva is signed in to herself, in OpenAI's own order.
fn of_own(data: &Path, account: &str, place: &str) -> Option<Vec<Offer>> {
    use eva_turns::plan::{self, sign_in::{Trouble, FOLDER}};
    let id = plan::id(account)?;
    let models = match plan::models(data, id, false) {
        Err(Trouble::SignIn | Trouble::PlanOff | Trouble::UnknownAccount) => return None,
        models => models.unwrap_or_default(),
    };
    Some(models.into_iter().map(|model| {
        let kind = LaneKind::ChatGpt { folder: data.join(FOLDER).to_string_lossy().into_owned(), account: id.into(), model: model.id.clone() };
        let chosen = Chosen { account: account.into(), name: short(&model.id), model: model.id, ..Chosen::default() };
        Offer { chosen, place: place.into(), ..Offer::default() }.facts(&as_lane(kind))
    }).collect())
}

enum Heard {
    /// The models of the ChatGPT plan of this account. `None` when nobody is signed in.
    Plan(String, Option<Vec<Offer>>),
    /// Models of a signed-in vendor program, or `None` when signed out.
    Program(eva_programs::Agent, Option<Vec<Offer>>),
    /// Models of a server.
    There(Vec<Offer>),
    /// A place in the list does not answer.
    Silent(String),
    /// The thinking levels a local server reported for one model.
    Levels { address: String, model: String, levels: Option<Vec<&'static str>> },
}

/// Look which places answer. Every place is asked on its own thread, and the end of the channel
/// says that all of them are done.
fn look(data: &Path, offers: &[Offer], scan: bool) -> Receiver<Heard> {
    look_with(data, offers, scan, eva_programs::process::PROBE_TIMEOUT)
}

fn look_with(data: &Path, offers: &[Offer], scan: bool, program_timeout: Duration) -> Receiver<Heard> {
    let (send, heard) = channel();
    let lanes = lanes(data);
    let mut places: BTreeMap<String, (Vec<String>, bool)> = BTreeMap::new();
    for offer in offers.iter().filter(|offer| !offer.unopened) {
        let of_lane = lanes.iter().find(|lane| lane.id == offer.chosen.lane && lane.kind == "openai");
        let address = of_lane.map(|lane| lane.reach.base_url.clone()).unwrap_or_else(|| offer.chosen.server.clone());
        // A service on the internet is not asked because a list was opened.
        if address.is_empty() || !eva_harness::is_nearby(&address) {
            continue;
        }
        let model = if !offer.chosen.model.is_empty() {
            offer.chosen.model.clone()
        } else {
            of_lane.map(|lane| lane.reach.model.clone()).unwrap_or_default()
        };
        let keyless = of_lane.map_or(offer.chosen.key_env.is_empty(), |lane| lane.key_spec.is_none() && lane.reach.inline_key.is_empty());
        let entry = places.entry(address).or_insert_with(|| (Vec::new(), keyless));
        entry.1 &= keyless;
        if !entry.0.contains(&model) {
            entry.0.push(model);
        }
    }
    for (address, (models, keyless)) in places {
        let send: Sender<Heard> = send.clone();
        std::thread::spawn(move || {
            // One that wants a key, or shows no list, is there all the same.
            match eva_endpoints::probe(&address, "") {
                Err(why) if why.to_string().starts_with("Nothing answered") => {
                    let _ = send.send(Heard::Silent(address));
                }
                Ok(found) if keyless => {
                    let mut asked = Vec::new();
                    for model in models {
                        let target = if model.is_empty() {
                            found.models.first().map(|m| m.id.clone()).unwrap_or_default()
                        } else {
                            model
                        };
                        if target.is_empty() || asked.contains(&target) {
                            continue;
                        }
                        asked.push(target.clone());
                        if eva_turns::known_thinking(&address, &target) == eva_turns::Thinking::Unknown {
                            eva_turns::ask_server(&address, &target);
                        }
                        let lane = server_lane(&address, &target);
                        let levels = levels_of(&lane, &target);
                        let _ = send.send(Heard::Levels { address: address.clone(), model: target, levels });
                    }
                }
                _ => {}
            }
        });
    }
    // The tests are not about the account of whoever runs them.
    let (plans, own) = (super::accounts::plans(data), super::accounts::own_plans(data));
    for account in offers.iter().filter(|offer| !cfg!(test) && is_plan(offer)).map(|offer| offer.chosen.account.clone()) {
        let (send, place) = (send.clone(), place_of_plan(&plans, &own, &account));
        if is_own(&account) {
            let data = data.to_path_buf();
            std::thread::spawn(move || {
                let models = of_own(&data, &account, &place);
                let _ = send.send(Heard::Plan(account, models));
            });
            continue;
        }
        let Some(codex_bin) = crate::program_lookup::find_agent(eva_plugins::sign_ins::CODEX.command) else {
            let _ = send.send(Heard::Plan(account, None));
            continue;
        };
        let home = super::accounts::home_of(data, &account);
        std::thread::spawn(move || {
            let sign_in = eva_turns::codex::SignIn { program: codex_bin.to_string_lossy().into_owned(), home };
            let models = eva_turns::codex::models(&sign_in);
            let _ = send.send(Heard::Plan(account.clone(), of_plan(&account, &place, models)));
        });
    }
    if scan {
        let (prog_tx, prog_rx) = channel();
        super::programs::probe_all(data, program_timeout, prog_tx);
        let send_prog = send.clone();
        std::thread::spawn(move || {
            for (agent, found) in prog_rx {
                if send_prog.send(Heard::Program(agent, found)).is_err() {
                    break;
                }
            }
        });
        let data = data.to_path_buf();
        std::thread::spawn(move || {
            for server in scan_servers(&data).endpoints {
                for model in server.models.iter().filter(|m| eva_endpoints::can_chat(&m.id)).take(4) {
                    if eva_turns::known_thinking(&server.base, &model.id) == eva_turns::Thinking::Unknown {
                        eva_turns::ask_server(&server.base, &model.id);
                    }
                }
                let _ = send.send(Heard::There(of_server(&server.base, &server.models, &Chosen::default())));
            }
        });
    }
    heard
}

/// What there is on this computer, for the first start. At most this many rows.
pub(crate) fn found(data: &Path, last: &Last) -> Vec<(String, String)> {
    let mut offers = known(data, last, None);
    let plan: Vec<Offer> = offers.iter().filter(|offer| is_plan(offer)).cloned().collect();
    for heard in look_with(data, &plan, true, super::programs::FIRST_SCREEN_PROBE) {
        if let Heard::There(_) | Heard::Plan(_, None) | Heard::Program(_, _) = heard {
            hear(&mut offers, heard, data);
        }
    }
    pick_found(offers)
}

#[cfg(test)]
/// Like [`found`], with injected vendor-program lookup and Codex sign-in check so tests never
/// inspect real installations on the host.
pub(crate) fn found_with(
    data: &Path,
    last: &Last,
    find_agent: &dyn Fn(&str) -> Option<std::path::PathBuf>,
    codex_signed_in: &dyn Fn(&str) -> bool,
) -> Vec<(String, String)> {
    let mut offers = known_with_agents(data, last, None, None, find_agent);
    let plan_accounts: Vec<String> = offers
        .iter()
        .filter(|offer| is_plan(offer) && !is_own(&offer.chosen.account))
        .map(|offer| offer.chosen.account.clone())
        .collect();
    for account in plan_accounts {
        if !codex_signed_in(&account) {
            hear(&mut offers, Heard::Plan(account, None), data);
        }
    }
    pick_found(offers)
}

fn pick_found(offers: Vec<Offer>) -> Vec<(String, String)> {
    let usable: Vec<Offer> = offers
        .into_iter()
        .filter(|offer| {
            !offer.rare
                && !offer.unopened
                && offer.note != NOT_SIGNED_IN
                && !(is_plan(offer) && !offer.blocked.is_empty())
        })
        .collect();
    // Spread across distinct places so one program with many models does not crowd out the others.
    let mut seen_places: Vec<String> = Vec::new();
    let mut picked = Vec::new();
    for offer in &usable {
        if !seen_places.contains(&offer.place) {
            seen_places.push(offer.place.clone());
            picked.push(format_found(offer));
        }
    }
    if picked.len() < 5 {
        for offer in &usable {
            let row = format_found(offer);
            if !picked.contains(&row) {
                picked.push(row);
            }
            if picked.len() >= 5 {
                break;
            }
        }
    }
    picked
}

fn format_found(offer: &Offer) -> (String, String) {
    let name = if !offer.chosen.program.is_empty() {
        format!("{} · {}", offer.chosen.words(), offer.place)
    } else {
        offer.chosen.words()
    };
    let tail = if !offer.chosen.program.is_empty() {
        offer.price.clone()
    } else {
        [offer.place.as_str(), offer.price.as_str()]
            .into_iter()
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(", ")
    };
    (name, tail)
}

/// The rows of the list. A key that costs money must not stand first only because it was there
/// before the models of this computer, so it waits for them.
fn rows(offers: &[Offer], filling: bool) -> Vec<Row> {
    offers.iter().map(|offer| if filling && offer.unopened { Row::default() } else { offer.row() }).take_while(|row| !row.cells.is_empty()).collect()
}

pub(crate) fn keys(offers: &[Offer]) -> String {
    let levels = if offers.iter().any(|offer| !offer.rare && !offer.levels.is_empty()) { "Left Right thinking · " } else { "" };
    let more = match offers.iter().filter(|offer| offer.rare).count() {
        0 => String::new(),
        more => format!("type to find {more} more · "),
    };
    format!("Enter takes it · {levels}{more}Esc closes")
}

const LOOKING: &str = "looking …";

/// Placeholder row shown while a program is being probed in the background (e.g. right after `/login`).
pub(crate) fn looking_program(agent: eva_programs::Agent) -> Offer {
    let place = agent.label().to_string();
    let price = agent.price().to_string();
    let chosen = Chosen {
        program: agent.id().into(),
        name: place.clone(),
        cost: price.clone(),
        ..Chosen::default()
    };
    Offer {
        chosen,
        place,
        price,
        note: LOOKING.into(),
        blocked: LOOKING.into(),
        also: format!("{} {} {}", agent.id(), agent.binary(), agent.aliases()),
        ..Offer::default()
    }
}

/// Ensure a `"looking …"` row stands in `offers` for `agent` when it has no cached rows yet.
pub(crate) fn ensure_looking_program(offers: &mut Vec<Offer>, agent: eva_programs::Agent) {
    if !offers.iter().any(|o| o.chosen.program == agent.id()) {
        add(offers, vec![looking_program(agent)]);
    }
}

/// Opens the sign-in, for everything that is not in the list yet.
fn sign_in() -> Offer {
    let chosen = Chosen { name: "Sign in …".into(), ..Chosen::default() };
    Offer { chosen, place: "a plan, a service or a key".into(), also: "/login add account".into(), unopened: true, sign_in: true, ..Offer::default() }
}

const OTHER: &str = "Another address …";

/// Put models that were found behind those that Eva knows, and before what costs a question first.
fn add(offers: &mut Vec<Offer>, more: Vec<Offer>) {
    let at = offers.iter().rposition(|offer| !offer.unopened && offer.chosen.account.is_empty()).map_or(0, |at| at + 1);
    offers.splice(at..at, more);
}

fn sync_view(
    base_offers: &[Offer],
    visible_offers: &mut Vec<Offer>,
    table: &mut Table,
    last_find: &mut String,
    dirty: &mut bool,
) {
    let find_changed = *last_find != table.find;
    if !*dirty && !find_changed {
        return;
    }
    let filling = table.filling;
    let had_nitro = query_mentions_nitro(last_find);
    let wants_nitro = query_mentions_nitro(&table.find);
    if *dirty || had_nitro != wants_nitro {
        *visible_offers = with_nitro_offers(base_offers, &table.find);
        table.refill(rows(visible_offers, filling));
        table.keys = keys(base_offers);
    }
    table.secret_exempt = is_exact_validated_model(visible_offers, &table.find, filling);
    *last_find = table.find.clone();
    *dirty = false;
}

fn has_matches(offers: &[Offer], find: &str) -> bool {
    if !matches(offers, find).is_empty() {
        return true;
    }
    with_level(find).is_some_and(|(name, level)| {
        matches(offers, name).into_iter().any(|at| offers[at].levels.iter().any(|one| one == level))
    })
}

/// Let the person choose a model from the one list that there is. `find` narrows it from the
/// start; when only one fits then, it is taken without a question.
pub(crate) fn choose<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    data: &Path,
    now: Option<&Chosen>,
    title: &str,
    find: &str,
) -> io::Result<Option<Chosen>> {
    let last = Last::of(std::fs::read_to_string(super::last::file(data)).ok().as_deref());
    let all = || known(data, &last, now).into_iter().chain([sign_in()]).collect::<Vec<_>>();
    let mut base_offers = all();
    let (find, show) = find.strip_suffix(SHOW).map_or((find, false), |find| (find, true));
    if show {
        if let Some(agent) = eva_programs::Agent::parse(find) {
            ensure_looking_program(&mut base_offers, agent);
        }
    }
    let mut heard = Some(look(data, &base_offers, true));
    let mut table = Table {
        title: title.into(),
        rows: Vec::new(),
        other: Some(OTHER.into()),
        between: Some(2),
        gives_way: vec![4, 5, 3],
        keys: keys(&base_offers),
        #[cfg(feature = "full")]
        empty: "No model found on this computer. eva setup chooses and downloads one that fits.".into(),
        #[cfg(not(feature = "full"))]
        empty: "No model found on this computer. Press Ctrl+X for a model server, or run eva lanes add.".into(),
        filling: true,
        find: find.trim().into(),
        secret: Some(eva_plugins::sign_ins::looks_like_key),
        ..Table::default()
    };
    let find = find.trim();
    if !find.is_empty() && !show {
        if let Some(chosen) = by_words(&base_offers, find) {
            return Ok(Some(chosen));
        }
        let resolved = with_nitro_offers(&base_offers, find);
        if !has_matches(&resolved, find) {
            if let Some(channel) = heard.take() {
                for news in channel {
                    hear(&mut base_offers, news, data);
                }
            }
            table.filling = false;
            if let Some(chosen) = by_words(&base_offers, find) {
                return Ok(Some(chosen));
            }
            let resolved = with_nitro_offers(&base_offers, find);
            if !has_matches(&resolved, find) {
                screen.say(&format!("No model called \"{find}\"."), Paint::warn)?;
                table.find.clear();
            }
        }
    }
    let mut visible_offers = Vec::new();
    let mut last_find = String::new();
    let mut dirty = true;
    sync_view(&base_offers, &mut visible_offers, &mut table, &mut last_find, &mut dirty);
    if !find.is_empty() && !show && !table.find.is_empty() && table.shown().is_empty() {
        table.find.clear();
        sync_view(&base_offers, &mut visible_offers, &mut table, &mut last_find, &mut dirty);
    }
    loop {
        sync_view(&base_offers, &mut visible_offers, &mut table, &mut last_find, &mut dirty);
        let choice = screen.table(&mut table, |table| {
            if let Some(channel) = &heard {
                loop {
                    match channel.try_recv() {
                        Ok(news) => {
                            hear(&mut base_offers, news, data);
                            dirty = true;
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            base_offers.retain(|offer| offer.note != LOOKING);
                            (heard, table.filling) = (None, false);
                            dirty = true;
                            break;
                        }
                    }
                }
            }
            sync_view(&base_offers, &mut visible_offers, table, &mut last_find, &mut dirty);
        })?;
        match choice {
            Choice::Made(Took::Row(row, level)) => {
                let offer = visible_offers[row].clone();
                if offer.sign_in {
                    let place = login_place(data, now);
                    match crate::login::run(screen, &place, "")? {
                        crate::login::Done::Models(model) => {
                            base_offers = all();
                            (table.at, table.find, table.filling, table.secret_exempt) =
                                (0, model.trim_end_matches(SHOW).into(), true, false);
                            heard = Some(look(data, &base_offers, true));
                            dirty = true;
                        }
                        crate::login::Done::Through(one) => {
                            base_offers = all();
                            if let Some(agent) = eva_programs::Agent::parse(one.answers_as()) {
                                ensure_looking_program(&mut base_offers, agent);
                            }
                            (table.at, table.find, table.filling, table.secret_exempt) =
                                (0, one.answers_as().into(), true, false);
                            heard = Some(look(data, &base_offers, true));
                            dirty = true;
                        }
                        _ => {}
                    }
                    continue;
                }
                if offer.unopened {
                    // The person chose this service, so it may be asked now.
                    match models_at(screen, &offer.chosen)? {
                        Ok(more) => {
                            base_offers = more;
                            (table.at, table.find, table.other, heard, table.filling, table.secret_exempt) =
                                (0, String::new(), None, None, false, false);
                            dirty = true;
                        }
                        Err(why) => screen.say(&why, Paint::bad)?,
                    }
                    continue;
                }
                if offer.note == NOT_SIGNED_IN {
                    let place = login_place(data, now);
                    if let crate::login::Done::Models(model) = crate::login::run(screen, &place, PLAN)? {
                        base_offers = all();
                        (table.at, table.find, table.filling, table.secret_exempt) =
                            (0, model.trim_end_matches(SHOW).into(), true, false);
                        heard = Some(look(data, &base_offers, true));
                        dirty = true;
                    }
                    continue;
                }
                let mut chosen = offer.chosen;
                if let Some(level) = offer.levels.get(level) {
                    // Enter accepts the displayed level, including a pasted
                    // explicit High. An unknown server stays unconfigured.
                    if level != OWN || !chosen.effort.is_empty() || !offer.default_level.is_empty() {
                        chosen.effort = level.clone();
                    }
                }
                return Ok(Some(chosen));
            }
            Choice::Made(Took::Other) => {
                let Choice::Made(address) = screen.ask_line("Address of the model server, for example 127.0.0.1:8080:", false)? else { continue };
                if address.trim().is_empty() {
                    continue;
                }
                match models_at(screen, &Chosen { server: address.trim().into(), ..Chosen::default() })? {
                    Ok(more) => {
                        base_offers.splice(0..0, more);
                        label_openrouter_accounts(&mut base_offers, &lanes(data));
                        (table.at, table.find, table.secret_exempt) = (0, String::new(), false);
                        dirty = true;
                    }
                    Err(why) => screen.say(&why, Paint::bad)?,
                }
            }
            Choice::Made(Took::Typed) => {
                // A key that was pasted into the list, where nobody saw it.
                let place = login_place(data, now);
                let key = std::mem::take(&mut table.find);
                table.secret_exempt = false;
                if let crate::login::Done::Models(model) = crate::login::with_key(screen, &place, key)? {
                    base_offers = all();
                    (table.at, table.find, table.filling) = (0, model.trim_end_matches(SHOW).into(), true);
                    heard = Some(look(data, &base_offers, true));
                    dirty = true;
                }
            }
            Choice::Made(Took::Tab | Took::Delete(_) | Took::Undo) => {}
            Choice::Back | Choice::Interrupt => return Ok(None),
        }
    }
}

fn login_place(data: &Path, now: Option<&Chosen>) -> crate::login::Place {
    let mut place = crate::login::Place::here(data);
    place.answers = now.map(Chosen::words);
    place
}

/// Resolve a model name typed with `-m` outside a terminal, using the same list and matching as `choose`.
pub(crate) fn find(data: &Path, wanted: &str) -> Result<Chosen, String> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return Err("Name a model after -m. eva lanes lists your models.".into());
    }
    let last = Last::of(std::fs::read_to_string(super::last::file(data)).ok().as_deref());
    let mut offers = known(data, &last, None);
    offers.retain(|offer| !offer.unopened);
    if let Some(chosen) = pick(&offers, wanted)? {
        return Ok(chosen);
    }
    let mut scanned = Vec::new();
    for server in scan_servers(data).endpoints {
        scanned.extend(of_server(&server.base, &server.models, &Chosen::default()));
    }
    hear(&mut offers, Heard::There(scanned), data);
    if let Some(chosen) = pick(&offers, wanted)? {
        return Ok(chosen);
    }
    let (head, submodel) = wanted.split_once('/').map_or((wanted, ""), |(a, b)| (a, b.trim()));
    if let Some(agent) = eva_programs::Agent::parse(head) {
        if super::programs::find_bin(agent).is_some() {
            return Ok(Chosen {
                program: agent.id().into(),
                model: submodel.into(),
                name: if submodel.is_empty() { agent.label().into() } else { submodel.into() },
                cost: agent.price().into(),
                ..Chosen::default()
            });
        }
    }
    let names: Vec<String> = offers.iter().take(6).map(|offer| offer.chosen.words()).filter(|name| !name.is_empty()).collect();
    if names.is_empty() {
        Err(format!("No model called \"{wanted}\". eva lanes lists your models."))
    } else {
        Err(format!("No model called \"{wanted}\". Choose one of: {}.", names.join(", ")))
    }
}

fn pick(offers: &[Offer], wanted: &str) -> Result<Option<Chosen>, String> {
    let resolved = with_nitro_offers(offers, wanted);
    let hits = matches(&resolved, wanted);
    match hits.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(resolved[*one].chosen.clone())),
        many => {
            let mut seen_names: Vec<String> = Vec::new();
            let mut dup_name = false;
            for at in many.iter().take(6) {
                let name = resolved[*at].chosen.words();
                if seen_names.contains(&name) {
                    dup_name = true;
                    break;
                }
                seen_names.push(name);
            }
            let names: Vec<String> = many
                .iter()
                .take(6)
                .map(|at| {
                    let offer = &resolved[*at];
                    let name = offer.chosen.words();
                    if dup_name && !offer.place.is_empty() {
                        format!("{name} ({})", offer.place)
                    } else {
                        name
                    }
                })
                .collect();
            Err(format!("\"{wanted}\" fits more than one model: {}. Type more of the name.", names.join(", ")))
        }
    }
}

/// The models that these words name. One that only the list of a service names comes last, so that
/// a key more changes nothing about the words that worked before. Distinct accounts offering the
/// same model and explicit Nitro matches are never silently shadowed by one account's recent row.
fn matches(offers: &[Offer], find: &str) -> Vec<usize> {
    let hits = all_matches(offers, find);
    let common: Vec<usize> = hits.iter().copied().filter(|at| !offers[*at].rare).collect();
    if common.is_empty() {
        return hits;
    }
    let nitro_query = query_mentions_nitro(find);
    let keep_rare = |r: usize| {
        let ro = &offers[r];
        if nitro_query && is_openrouter_nitro(ro.server_url(), ro.model_id()) {
            return true;
        }
        common.iter().any(|&c| {
            let co = &offers[c];
            !co.server_url().is_empty()
                && same_server(co.server_url(), ro.server_url())
                && co.credential != ro.credential
                && !co.model_id().is_empty()
                && co.model_id().eq_ignore_ascii_case(ro.model_id())
        })
    };
    hits.into_iter().filter(|&at| !offers[at].rare || keep_rare(at)).collect()
}

fn all_matches(offers: &[Offer], find: &str) -> Vec<usize> {
    let find = find.trim();
    if find.is_empty() {
        return Vec::new();
    }
    let exact_name = |offer: &Offer| {
        // The name of a lane means its own model, not another one with the same sign-in.
        let lane = if offer.model.is_empty() || offer.model_id() == offer.model { offer.chosen.lane.as_str() } else { "" };
        [offer.chosen.name.as_str(), lane]
            .into_iter()
            .any(|name| !name.is_empty() && name.eq_ignore_ascii_case(find))
    };
    let hits: Vec<usize> = (0..offers.len()).filter(|at| exact_name(&offers[*at])).collect();
    if !hits.is_empty() {
        return hits;
    }
    let exact_model = |offer: &Offer| {
        let model = offer.model_id();
        !model.is_empty() && (model.eq_ignore_ascii_case(find) || short(model).eq_ignore_ascii_case(find))
    };
    let hits: Vec<usize> = (0..offers.len()).filter(|at| exact_model(&offers[*at])).collect();
    if !hits.is_empty() {
        return hits;
    }
    let words = |offer: &Offer| {
        let text = format!("{} {} {} {} {}", offer.chosen.words(), offer.chosen.lane, offer.model_id(), offer.place, offer.also).to_lowercase();
        find.to_lowercase().split_whitespace().all(|word| text.contains(word))
    };
    (0..offers.len()).filter(|at| words(&offers[*at])).collect()
}

/// The only model that these words name. One whose name is exactly that comes first.
fn only(offers: &[Offer], find: &str) -> Option<usize> {
    let hits = matches(offers, find);
    (hits.len() == 1).then(|| hits[0])
}

/// The model that `/model WORDS` names, also with a thinking level behind it: `carbon high`.
fn by_words(offers: &[Offer], find: &str) -> Option<Chosen> {
    let resolved = with_nitro_offers(offers, find);
    if let Some(at) = only(&resolved, find) {
        return (!is_plan(&resolved[at]) && !resolved[at].sign_in).then(|| resolved[at].chosen.clone());
    }
    let (name, level) = with_level(find)?;
    let offer = &resolved[only(&resolved, name)?];
    offer.levels.iter().any(|one| one == level).then(|| {
        Chosen { effort: level.into(), ..offer.chosen.clone() }
    })
}

fn hear(offers: &mut Vec<Offer>, news: Heard, data: &Path) {
    match news {
        Heard::There(more) => {
            let mut new = Vec::new();
            for (index, offer) in more.into_iter().enumerate() {
                match offers.iter_mut().find(|there| there.same_as(&offer, index == 0)) {
                    Some(there) => {
                        there.room = offer.room;
                        there.levels = offer.levels;
                        if there.chosen.effort.is_empty() {
                            there.default_level = offer.default_level;
                        }
                    }
                    None => new.push(offer),
                }
            }
            add(offers, new);
        }
        Heard::Plan(account, None) => {
            if let Some(plan) = offers.iter_mut().find(|offer| is_plan(offer) && offer.chosen.account == account) {
                if account == PLAN {
                    plan.note = NOT_SIGNED_IN.into();
                } else if is_own(&account) {
                    plan.blocked = "sign in again: /login chatgpt".into();
                } else {
                    plan.blocked = "sign in again under Models".into();
                }
            }
        }
        Heard::Plan(account, Some(more)) => {
            // Codex can be busy or too old to say what there is. Then the plan stays as one row.
            let Some(at) = offers.iter().position(|offer| is_plan(offer) && offer.chosen.account == account).filter(|_| !more.is_empty()) else { return };
            let more: Vec<Offer> = more.into_iter().filter(|new| !offers.iter().any(|there| there.same_as(new, false))).collect();
            offers.splice(at..=at, more);
        }
        Heard::Silent(address) => {
            let lanes = lanes(data);
            for offer in offers.iter_mut() {
                let lane = lanes.iter().find(|lane| lane.id == offer.chosen.lane);
                let url = lane.map(|lane| lane.reach.base_url.as_str()).unwrap_or_else(|| offer.server_url());
                if !url.is_empty() && same_server(url, &address) {
                    offer.blocked = "does not answer".into();
                }
            }
        }
        Heard::Program(agent, None) => {
            let id = agent.id();
            offers.retain(|offer| offer.chosen.program != id || offer.note == "in use");
            for offer in offers.iter_mut().filter(|offer| offer.chosen.program == id && offer.note == "in use") {
                offer.blocked = format!("sign in: {}", agent.login());
            }
        }
        Heard::Program(agent, Some(more)) => {
            let id = agent.id();
            let mut new = Vec::new();
            offers.retain(|offer| offer.chosen.program != id || offer.note == "in use");
            for offer in more {
                match offers.iter_mut().find(|there| there.same_as(&offer, false)) {
                    Some(there) => {
                        there.room = offer.room;
                        there.levels = offer.levels;
                        there.default_level = offer.default_level;
                        there.blocked.clear();
                    }
                    None => new.push(offer),
                }
            }
            add(offers, new);
        }
        Heard::Levels { address, model, levels } => {
            let lanes = lanes(data);
            let preferred = eva_turns::preferred_effort(levels.as_deref().unwrap_or_default());
            let levels = list_levels_with(levels, "").0;
            for offer in offers.iter_mut() {
                let lane = lanes.iter().find(|lane| lane.id == offer.chosen.lane);
                let same_address = offer.chosen.server == address || lane.is_some_and(|lane| lane.reach.base_url == address);
                if !same_address {
                    continue;
                }
                let offer_model = if !offer.chosen.model.is_empty() {
                    offer.chosen.model.as_str()
                } else {
                    lane.map_or("", |lane| lane.reach.model.as_str())
                };
                if offer_model.is_empty() || offer_model == model {
                    offer.levels = levels.clone();
                    if offer.chosen.effort.is_empty() {
                        offer.default_level = preferred.into();
                    }
                }
            }
        }
    }
}

/// Ask one server which models it has.
fn models_at<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Chosen) -> io::Result<Result<Vec<Offer>, String>> {
    if let Some(why) = eva_plugins::sign_ins::why_closed(&place.server) {
        return Ok(Err(why.into()));
    }
    screen.set_status(&format!("Asking {} …", whereabouts(&place.server)))?;
    screen.frame()?;
    let key = eva_router::own_key(&place.key_env).unwrap_or_default();
    let (send, answer) = channel();
    let address = place.server.clone();
    std::thread::spawn(move || {
        let _ = send.send(eva_endpoints::probe(&address, &key));
    });
    let answer = answer.recv_timeout(Duration::from_secs(10));
    screen.set_status("")?;
    Ok(match answer {
        Ok(Ok(server)) => {
            let offers = of_server(&server.base, &server.models, place);
            let key = !matches!(server.auth, eva_endpoints::AuthState::None | eva_endpoints::AuthState::Accepted);
            match offers.is_empty() {
                false => Ok(offers),
                true if key => Err(format!("{} wants a key. Set it up once, with the key hidden while you type it: eva lanes add NAME --url {} --model MODEL --key-from-vault", whereabouts(&server.base), server.base)),
                true => Err(format!("{} lists no models.", server.base)),
            }
        }
        Ok(Err(why)) => Err(why.to_string()),
        Err(_) => Err(format!("{} does not answer.", place.server)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ChatArgs;

    fn at_start(data: &Path, folder: &Path, last: &Last, args: &HarnessCommonArgs) -> Option<Chosen> {
        super::at_start(data, folder, last, args).map(|(chosen, _)| chosen)
    }

    fn args(options: &[&str]) -> HarnessCommonArgs {
        ChatArgs::of(options).common
    }

    fn data(lanes: &str) -> tempfile::TempDir {
        let data = tempfile::tempdir().unwrap();
        std::fs::write(data.path().join("eva.toml"), lanes).unwrap();
        data
    }

    const LANES: &str = r#"
[[lanes]]
id = "home-1"
label = "Demo 32B"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:9/v1"
model = "demo-32b"
[[lanes]]
id = "away"
kind = "openai"
enabled = true
base_url = "https://models.example.com/v1"
model = "vendor/harbour-large"
"#;

    #[test]
    fn destinations_with_different_accounts_or_queries_are_distinct() {
        let local = "http://127.0.0.1:8080";
        assert!(same_server(local, "HTTP://localhost:8080/v1/"));
        assert!(!same_server(local, "http://localhost.example.com:8080"));
        for (one, other) in [
            ("https://models.example.com?team=a", "https://models.example.com?team=b"),
            ("https://demo@models.example.com", "https://test@models.example.com"),
        ] {
            assert!(same_server(one, one));
            assert!(!same_server(one, other));
        }
    }

    #[test]
    fn only_a_server_nearby_is_called_free_without_a_price() {
        for (base, price) in [("http://127.0.0.1:9/v1", "free"), ("http://192.168.1.10:8080/v1", "free"), ("https://llm.example.com/v1", ""), ("http://203.0.113.7:8080/v1", "")] {
            assert_eq!(Offer::default().facts(&server_lane(base, "demo-32b")).price, price, "{base}");
        }
    }

    #[test]
    fn a_new_conversation_takes_what_was_asked_for_then_the_folders_own_then_the_first_lane() {
        let data = data(LANES);
        let (here, there) = (Path::new("/home/user/demo-repo"), Path::new("/home/user/other"));
        let mut last = Last::default();
        let start = |last: &Last, folder: &Path, options: &[&str]| at_start(data.path(), folder, last, &args(options)).unwrap();
        assert_eq!(start(&last, here, &[]).words(), "Demo 32B");
        last.chose(here, &Chosen { lane: "away".into(), name: "harbour-large".into(), effort: "high".into(), ..Chosen::default() }, 5);
        assert_eq!((start(&last, here, &[]).lane.as_str(), start(&last, there, &[]).lane.as_str()), ("away", "home-1"));
        assert_eq!(start(&last, here, &["--server", "http://127.0.0.1:7"]).server, "http://127.0.0.1:7");
        let other = start(&last, here, &["--model", "vendor/harbour-small"]);
        assert_eq!((other.lane.as_str(), other.words()), ("away", "harbour-small".into()));
        // A lane that is gone, and no lane at all.
        last.chose(here, &Chosen { lane: "gone".into(), ..Chosen::default() }, 6);
        assert_eq!(start(&last, here, &[]).lane, "home-1");
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(at_start(empty.path(), here, &Last::default(), &args(&[])), None);
    }

    #[test]
    fn a_local_provider_or_lost_folder_pin_never_starts_on_a_hosted_model() {
        let data = data(r#"
            [[lanes]]
            id = "remote"
            kind = "openai"
            base_url = "https://example.com/v1"
            model = "demo-large"
        "#);
        let folder = Path::new("/demo");
        let mut last = Last::default();
        std::fs::write(data.path().join("settings.toml"), "[model]\nprovider = \"local\"\n").unwrap();
        let local = at_start(data.path(), folder, &last, &args(&[])).unwrap();
        assert_eq!((local.provider.as_str(), local.lane.as_str()), ("local", ""));
        last.chose(folder, &Chosen { lane: "gone".into(), ..Chosen::default() }, 1);
        let catalog = r#"{"presets":[{"name":"daily","primary":"remote"}],"active":"daily"}"#;
        std::fs::write(data.path().join("native-presets.json"), catalog).unwrap();
        assert_eq!(at_start(data.path(), folder, &last, &args(&[])), None);
        assert_eq!(at_start(data.path(), folder, &last, &args(&["--preset", "daily"])).unwrap().lane, "remote");
    }

    #[test]
    fn native_default_follows_folder_choice_and_precedes_the_terminal_default() {
        let data = data(LANES);
        let folder = Path::new("/home/user/demo-repo");
        let mut last = Last::default();
        let start = |last: &Last, options: &[&str]| at_start(data.path(), folder, last, &args(options)).unwrap().lane;
        let catalog = r#"{"presets":[{"name":"coding","primary":"away","worker":"home-1"}],"active":"coding"}"#;
        std::fs::write(data.path().join("native-presets.json"), catalog).unwrap();
        assert_eq!(start(&last, &[]), "away");
        assert_eq!(start(&last, &["--lane", "home-1"]), "home-1");
        last.chose(folder, &Chosen { lane: "home-1".into(), ..Chosen::default() }, 1);
        assert_eq!(start(&last, &[]), "home-1");
        assert_eq!(start(&last, &["--preset", "coding"]), "away");
    }

    #[test]
    fn a_plan_that_is_signed_out_is_not_offered_and_does_not_answer_again() {
        let data = data(LANES);
        let (here, id) = (Path::new("/home/user/demo-repo"), "vp_0123456789abcdef0123456789abcdef");
        let of = |account: &str| Chosen { account: account.into(), model: "gpt-demo".into(), name: "GPT Demo".into(), ..Chosen::default() };
        let mut last = Last::default();
        last.chose(here, &of(id), 5);
        let offered = |last: &Last| known(data.path(), last, Some(&of(id))).iter().any(|offer| offer.chosen.account == id);
        super::super::accounts::tests::save_plan(data.path(), id, "Personal", "ready");
        assert!(offered(&last) && !is_left(data.path(), &of(id)));
        assert_eq!(at_start(data.path(), here, &last, &args(&[])).unwrap().account, id);
        rusqlite::Connection::open(data.path().join("eva.db")).unwrap().execute("DELETE FROM agent_profiles", []).unwrap();
        assert!(!offered(&last) && is_left(data.path(), &of(id)));
        assert_eq!(at_start(data.path(), here, &last, &args(&[])).unwrap().lane, "home-1");
        // The usual account and one that was named by hand are not Eva's to judge.
        assert!(!is_left(data.path(), &of(PLAN)) && !is_left(data.path(), &of("Personal")) && !is_left(data.path(), &of("")));
    }

    #[test]
    fn the_options_of_a_choice_reach_only_that_model() {
        let base = args(&["--allow", "files", "--thinking", "low"]);
        let there = Chosen { server: "http://127.0.0.1:8080".into(), model: "demo".into(), ..Chosen::default() }.args(&base);
        assert_eq!((there.server.as_deref(), there.model.as_deref(), there.thinking.as_deref()), (Some("http://127.0.0.1:8080"), Some("demo"), Some("low")));
        assert!(there.lane.is_none() && there.allow.is_some());
        let lane = Chosen { lane: "home-1".into(), server: "http://127.0.0.1:1".into(), effort: "high".into(), ..Chosen::default() }.args(&base);
        assert!(lane.server.is_none() && lane.lane.as_deref() == Some("home-1") && lane.thinking.as_deref() == Some("high"));
    }

    #[test]
    fn the_list_has_each_model_once_with_the_last_one_first() {
        let data = data(LANES);
        let mut last = Last::default();
        last.chose(Path::new("/a"), &Chosen { lane: "away".into(), name: "harbour-large".into(), effort: "low".into(), ..Chosen::default() }, 5);
        let mut offers = known(data.path(), &last, None);
        offers.retain(|offer| offer.chosen.account.is_empty() && !offer.unopened);
        let names: Vec<_> = offers.iter().map(|offer| (offer.chosen.words(), offer.place.as_str(), offer.note.as_str())).collect();
        assert_eq!(names, [("harbour-large".into(), "models.example.com", "last used"), ("Demo 32B".into(), "this computer", "")]);
        hear(&mut offers, Heard::Silent("http://127.0.0.1:9/v1".into()), data.path());
        assert_eq!(offers[1].blocked, "does not answer");
        assert_eq!((only(&offers, "demo"), only(&offers, "e"), only(&offers, "home-1")), (Some(1), None, Some(1)));
        let asked: Vec<_> = look(data.path(), &offers, false).into_iter().collect();
        assert!(matches!(&asked[..], [Heard::Silent(address)] if address.contains("127.0.0.1:9")), "nobody on the internet is asked");
    }

    const GOOGLE: &str = r#"
[[lanes]]
id = "gemini"
kind = "vertex"
enabled = true
model = "gemini-4-neon"
api_key_env = "DEMO_GOOGLE_KEY"
thinking_level = "xhigh"
"#;

    /// Name, level and place of every Gemini model in the list.
    fn gemini(data: &Path, last: &Last, sign_in: Option<(String, String)>) -> Vec<(String, String, String)> {
        let offers = known_with(data, last, None, sign_in).into_iter().filter(|offer| offer.model_id().starts_with("gemini-"));
        offers.map(|offer| (offer.model_id().to_string(), offer.chosen.effort.clone(), offer.chosen.lane.clone())).collect()
    }

    #[test]
    fn one_google_key_offers_all_gemini_4_models_with_their_levels() {
        let data = data(GOOGLE);
        let row = |model: &str, level: &str, lane: &str| (model.to_string(), level.to_string(), lane.to_string());
        let all = [row("gemini-4-neon", "xhigh", "gemini"), row("gemini-4-carbon", "high", "gemini"), row("gemini-4-hydrogen", "xhigh", "gemini")];
        assert_eq!(gemini(data.path(), &Last::default(), None), all, "Carbon has no xhigh");
        let levels = |model: &str| offered_levels(data.path(), &Chosen { lane: "gemini".into(), model: model.into(), ..Chosen::default() }).unwrap();
        assert_eq!(levels("gemini-4-neon"), ["low", "medium", "high", "xhigh"]);
        assert_eq!(levels("gemini-4-carbon"), ["low", "medium", "high"]);
        assert_eq!(levels("gemini-4-hydrogen"), ["low", "medium", "high", "xhigh"]);

        // Each is found by its name, and the name of the lane still means the model of the lane.
        let offers = known_with(data.path(), &Last::default(), None, None);
        assert_eq!(pick(&offers, "gemini-4-carbon").unwrap().unwrap().model, "gemini-4-carbon");
        assert_eq!(pick(&offers, "gemini").unwrap().unwrap().model, "gemini-4-neon");

        // A second lane with the same key adds nothing twice.
        let more = format!("{GOOGLE}{}", GOOGLE.replace("id = \"gemini\"", "id = \"carbon\"").replace("gemini-4-neon", "gemini-4-carbon").replace("xhigh", "low"));
        std::fs::write(data.path().join("eva.toml"), more).unwrap();
        let mut found = gemini(data.path(), &Last::default(), None);
        found.sort();
        assert_eq!(found, [row("gemini-4-carbon", "low", "carbon"), row("gemini-4-hydrogen", "xhigh", "gemini"), row("gemini-4-neon", "xhigh", "gemini")]);
    }

    #[test]
    fn a_chosen_gemini_model_stays_for_new_chats_and_an_older_choice_still_counts() {
        let data = data(GOOGLE);
        let carbon = Chosen { lane: "gemini".into(), model: "gemini-4-carbon".into(), name: "gemini-4-carbon".into(), effort: "medium".into(), ..Chosen::default() };
        let mut last = Last::default();
        last.chose(Path::new("/a"), &carbon, 5);
        let started = at_start(data.path(), Path::new("/a"), &last, &args(&[])).unwrap();
        assert_eq!((started.lane.as_str(), started.model.as_str(), started.effort.as_str()), ("gemini", "gemini-4-carbon", "medium"));
        let asked = started.args(&args(&[]));
        assert_eq!((asked.lane.as_deref(), asked.model.as_deref(), asked.thinking.as_deref()), (Some("gemini"), Some("gemini-4-carbon"), Some("medium")));
        let found = gemini(data.path(), &last, None);
        assert_eq!(found.len(), 3, "{found:?}");
        assert_eq!((found[0].0.as_str(), found[0].1.as_str()), ("gemini-4-carbon", "medium"), "the last one stands first");

        // Eva 0.26 kept only the lane.
        let mut last = Last::default();
        last.chose(Path::new("/a"), &Chosen { model: String::new(), ..carbon }, 5);
        assert_eq!(at_start(data.path(), Path::new("/a"), &last, &args(&[])).unwrap().model, "gemini-4-neon");
    }

    #[test]
    fn a_google_sign_in_that_is_gone_gives_way_to_the_key_with_the_same_model() {
        let data = data(GOOGLE);
        let mut last = Last::default();
        last.chose(Path::new("/a"), &Chosen { provider: "vertex".into(), project: "demo-project".into(), model: "gemini-4-carbon".into(), effort: "low".into(), ..Chosen::default() }, 5);
        let start = |signed_in| at_start_with(data.path(), Path::new("/a"), &last, &args(&[]), signed_in).unwrap();
        // A working, deliberately chosen project is not a request for a key.
        let (there, moved) = start(true);
        assert!(!moved);
        assert_eq!((there.provider.as_str(), there.project.as_str()), ("vertex", "demo-project"));
        let (gone, moved) = start(false);
        assert!(moved && by_key_now(&gone).contains("gemini-4-carbon answers with your API key now."), "{}", by_key_now(&gone));
        assert_eq!((gone.lane.as_str(), gone.model.as_str(), gone.effort.as_str()), ("gemini", "gemini-4-carbon", "low"));
        assert_eq!((gone.provider.as_str(), gone.project.as_str()), ("", ""), "nothing of the old sign-in is left");
        let db = rusqlite::Connection::open(data.path().join("eva.db")).unwrap();
        db.execute_batch("CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
            INSERT INTO settings VALUES ('models.order', '{\"takes_over\":false}');").unwrap();
        let (pinned, moved) = start(false);
        assert!(pinned.provider == "vertex" && !moved);
        db.execute("DELETE FROM settings WHERE key='models.order'", []).unwrap();
        // Without a key nothing else could answer, so the choice stays and its error says what to do.
        std::fs::write(data.path().join("eva.toml"), "").unwrap();
        let (same, moved) = start(false);
        assert!(same.provider == "vertex" && !moved);
    }

    #[test]
    fn a_level_behind_the_name_counts() {
        let data = data(GOOGLE);
        assert_eq!(with_level("carbon high"), Some(("carbon", "high")));
        assert_eq!(with_level("gemini-4 carbon High "), Some(("gemini-4 carbon", "high")));
        assert_eq!((with_level("high"), with_level("gemini-4 carbon")), (None, None));
        let (mut screen, _) = eva_tui::testing::Reader::sit((80, 24), vec![]);
        let took = choose(&mut screen, data.path(), None, "Model", "carbon low").unwrap().unwrap();
        assert_eq!((took.lane.as_str(), took.model.as_str(), took.effort.as_str()), ("gemini", "gemini-4-carbon", "low"));
    }

    /// Whoever types the command into the list of models finds the way there too.
    #[test]
    fn the_list_of_models_leads_to_the_sign_in() {
        let data = data(GOOGLE);
        let (mut screen, paper) = eva_tui::testing::Reader::sit((100, 30), vec![("a plan, a service or a key", vec![eva_tui::testing::press(eva_tui::KeyCode::Esc)])]);
        assert_eq!(choose(&mut screen, data.path(), None, "Model", &format!("/login{SHOW}")).unwrap(), None);
        assert!(!paper.text().contains("Nothing matches"), "{}", paper.text());
    }

    #[test]
    fn a_plan_that_its_provider_keeps_for_other_programs_is_not_asked() {
        let (mut screen, _) = eva_tui::testing::Reader::sit((80, 24), vec![]);
        let place = Chosen { server: "https://api.z.ai/api/coding/paas/v4".into(), ..Chosen::default() };
        let Err(why) = models_at(&mut screen, &place).unwrap() else { panic!("asked") };
        assert!(why.contains("only in the programs that it names"), "{why}");
    }

    #[test]
    fn a_key_that_was_pasted_in_models_offers_the_same_models_in_a_folder() {
        let data = data("");
        super::super::google::tests::save(data.path(), &[("adc_1", "", "gemini-4-neon", "xhigh")]);
        let found = gemini(data.path(), &Last::default(), None);
        assert_eq!(found.iter().map(|row| (row.0.as_str(), row.1.as_str(), row.2.as_str())).collect::<Vec<_>>(), [
            ("gemini-4-neon", "xhigh", "adc_1"), ("gemini-4-carbon", "high", "adc_1"), ("gemini-4-hydrogen", "xhigh", "adc_1"),
        ]);
        let started = at_start(data.path(), Path::new("/a"), &Last::default(), &args(&[])).unwrap();
        assert_eq!((started.lane.as_str(), started.model.as_str()), ("adc_1", "gemini-4-neon"), "nothing else is set up");
        // The settings file goes first, and its key is not shown a second time.
        std::fs::write(data.path().join("eva.toml"), GOOGLE).unwrap();
        assert!(gemini(data.path(), &Last::default(), None).iter().all(|row| row.2 == "gemini"));
        std::fs::write(data.path().join("eva.toml"), LANES).unwrap();
        assert_eq!(at_start(data.path(), Path::new("/a"), &Last::default(), &args(&[])).unwrap().lane, "home-1");
        assert_eq!(gemini(data.path(), &Last::default(), None).len(), 3);
    }

    #[test]
    fn a_service_account_with_a_project_offers_the_same_models_without_a_lane() {
        let data = data("");
        let sign_in = Some(("demo-project".to_string(), "global".to_string()));
        let found = gemini(data.path(), &Last::default(), sign_in.clone());
        assert_eq!(found.iter().map(|row| row.0.as_str()).collect::<Vec<_>>(), eva_model_vertex::GEMINI_CHOICES);
        let offers = known_with(data.path(), &Last::default(), None, sign_in);
        let hydrogen = pick(&offers, "gemini-4-hydrogen").unwrap().unwrap().args(&args(&[]));
        assert_eq!((hydrogen.provider, hydrogen.project.as_deref(), hydrogen.lane), (Some(Provider::Vertex), Some("demo-project"), None));
        assert!(gemini(data.path(), &Last::default(), None).is_empty(), "nothing is offered without a project");
    }

    #[test]
    fn models_are_named_shortly_and_those_without_words_are_left_out() {
        assert_eq!([short("vendor/demo-32b"), short("/models/demo-8b.gguf"), short("demo:8b")], ["demo-32b", "demo-8b", "demo:8b"]);
        assert!(eva_endpoints::can_chat("demo-32b") && !eva_endpoints::can_chat("demo-embed-large") && !eva_endpoints::can_chat("gpt-image-1"));
        assert_eq!([whereabouts("http://127.0.0.1:8080/v1"), whereabouts("http://gpu-box:80"), whereabouts("gpu-box")], ["this computer", "gpu-box", "gpu-box"]);
    }

    #[test]
    fn a_lane_gives_its_name_only_to_its_own_model() {
        let data = data("[[lanes]]\nid = \"local\"\nlabel = \"Demo 32B\"\nkind = \"openai\"\nenabled = true\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"vendor/demo-32b\"\n");
        let lanes = lanes(data.path());
        assert_eq!([called(lanes.first(), "vendor/demo-32b"), called(lanes.first(), "demo-8b"), called(None, "/models/demo-8b.gguf")], ["Demo 32B", "demo-8b", "demo-8b"]);
    }

    #[test]
    fn finding_a_model_by_name_matches_labels_ids_and_models_and_reports_ambiguity() {
        let data = data(LANES);
        let offers = known(data.path(), &Last::default(), None);
        assert_eq!(pick(&offers, "Demo 32B").unwrap().unwrap().lane, "home-1");
        assert_eq!(pick(&offers, "home-1").unwrap().unwrap().lane, "home-1");
        assert_eq!(pick(&offers, "demo-32b").unwrap().unwrap().lane, "home-1");
        assert_eq!(pick(&offers, "harbour").unwrap().unwrap().lane, "away");
        assert_eq!(pick(&offers, "vendor/harbour-large").unwrap().unwrap().lane, "away");
        assert!(pick(&offers, "e").unwrap_err().contains("fits more than one model"));
        assert_eq!(pick(&offers, "missing").unwrap(), None);
        let mut run = args(&["--continue", "--thinking", "low"]);
        Chosen { lane: "home-1".into(), effort: "high".into(), ..Chosen::default() }.apply_to(&mut run);
        assert_eq!((run.lane.as_deref(), run.thinking.as_deref(), run.continue_session), (Some("home-1"), Some("low"), true));
    }

    #[test]
    fn a_scanned_server_already_in_lanes_stands_once_and_named_places_do_not_claim_this_computer() {
        let data = data(
            r#"
[[lanes]]
id = "gpu-box"
label = "Harbour on gpu-box"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:18080/v1"
model = "harbour-30b"
[[lanes]]
id = "this-mac"
label = "Harbour on this Mac"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:8080/v1"
model = "harbour-30b"
[[lanes]]
id = "plain"
label = "Demo 32B"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:9090/v1"
model = "demo-32b"
"#,
        );
        let mut offers = known(data.path(), &Last::default(), None);
        offers.retain(|offer| offer.chosen.account.is_empty() && !offer.unopened);
        let places: Vec<(&str, &str)> = offers.iter().map(|o| (o.chosen.name.as_str(), o.place.as_str())).collect();
        assert_eq!(places, [
            ("Harbour on gpu-box", "127.0.0.1:18080"),
            ("Harbour on this Mac", "127.0.0.1:8080"),
            ("Demo 32B", "this computer"),
        ]);
        let scanned = vec![
            eva_endpoints::ModelInfo { id: "harbour-30b".into(), context: Some(262_144), loaded: None },
            eva_endpoints::ModelInfo { id: "other-7b".into(), context: Some(32_768), loaded: None },
        ];
        hear(&mut offers, Heard::There(of_server("http://localhost:8080/v1/", &scanned, &Chosen::default())), data.path());
        let names: Vec<&str> = offers.iter().map(|o| o.chosen.name.as_str()).collect();
        assert_eq!(names, ["Harbour on gpu-box", "Harbour on this Mac", "Demo 32B", "other-7b"]);
        assert_eq!(offers[1].room, "room 262k");
    }

    #[test]
    fn late_server_levels_suggest_high_without_overwriting_saved_choices() {
        let data = data("[[lanes]]\nid = \"demo\"\nkind = \"openai\"\nenabled = true\nbase_url = \"http://127.0.0.1:8080/v1\"\nmodel = \"demo-thinker\"\n");
        let mut offers = vec![configured(&lanes(data.path())[0])];
        let levels = |names| Heard::Levels {
            address: "http://127.0.0.1:8080/v1".into(), model: "demo-thinker".into(), levels: names,
        };
        let shown = |offer: &Offer| { let row = offer.row(); row.levels[row.level].clone() };
        hear(&mut offers, levels(None), data.path());
        assert_eq!(shown(&offers[0]), OWN);
        hear(&mut offers, levels(Some(vec!["low", "high", "xhigh"])), data.path());
        assert_eq!(shown(&offers[0]), "high");
        assert!(offers[0].chosen.effort.is_empty());
        assert_eq!(by_words(&offers, "demo default").unwrap().effort, OWN);
        std::fs::write(data.path().join("settings.toml"), "[local]\nthinking_level = \"low\"\n").unwrap();
        let mut saved = known_with(data.path(), &Last::default(), None, None);
        hear(&mut saved, levels(Some(vec!["low", "high", "xhigh"])), data.path());
        assert_eq!(shown(saved.iter().find(|o| o.chosen.lane == "demo").unwrap()), "low");
    }

    #[test]
    fn row_clamps_an_unsupported_effort_to_the_nearest_offered_level() {
        let data = data("[[lanes]]\nid = \"neon\"\nlabel = \"Gemini 4 Neon\"\nkind = \"vertex\"\nenabled = true\nproject_id = \"demo\"\nlocation = \"global\"\nmodel = \"gemini-4-neon\"\nthinking_level = \"max\"\n");
        let offer = configured(&lanes(data.path())[0]);
        assert_eq!(offer.levels, ["low", "medium", "high", "xhigh"]);
        assert_eq!(offer.default_level, "high");
        assert_eq!(offer.room, "room 1M");
        let row = offer.row();
        assert_eq!(row.levels[row.level], "xhigh");
        // When no thinking_level override is set, the row shows the model's real default level.
        let mut plain = offer.clone();
        plain.chosen.effort.clear();
        let plain_row = plain.row();
        assert_eq!(plain_row.levels[plain_row.level], "high");
    }

    #[test]
    fn vertex_key_lane_is_offered_and_started_without_a_project() {
        let data = data(
            "\
[[lanes]]
id = \"g-key\"
kind = \"vertex\"
enabled = true
model = \"gemini-4-neon\"
api_key_env = \"DEMO_VERTEX_KEY\"

[[lanes]]
id = \"g-adc\"
kind = \"vertex\"
enabled = true
project_id = \"demo-project\"
model = \"gemini-demo\"
",
        );
        let list = lanes(data.path());
        assert_eq!(list.len(), 2);
        assert_eq!(configured(&list[0]).place, "Vertex AI, API key");
        assert_eq!(configured(&list[1]).place, "Vertex AI");
        let start = at_start(data.path(), Path::new("/home/user/demo-repo"), &Last::default(), &args(&[])).unwrap();
        assert_eq!(start.lane, "g-key");
        // A saved chat says that it uses the key, so that it never changes to the other sign-in by itself.
        let sign_in = |start: Chosen| start.session_header(data.path()).unwrap().1.remove("sign_in");
        assert_eq!(sign_in(start).as_deref(), Some("api_key"));
        assert_eq!(sign_in(Chosen { lane: "g-adc".into(), ..Chosen::default() }), None);
    }

    #[test]
    fn unknown_model_name_says_so_and_shows_all_models() {
        let data = data(LANES);
        let (mut screen, paper) = eva_tui::testing::Reader::sit(
            (100, 24),
            vec![("Which model should answer?", vec![eva_tui::testing::press(eva_tui::KeyCode::Esc), eva_tui::testing::press(eva_tui::KeyCode::Esc)])],
        );
        let picked = choose(&mut screen, data.path(), None, "Which model should answer?", "foo").unwrap();
        screen.close().unwrap();
        assert_eq!(picked, None);
        let text = paper.text();
        assert!(text.contains("No model called \"foo\"."), "missing notice:\n{text}");
        assert!(text.contains("Demo 32B") && text.contains("harbour-large"), "list did not show all models:\n{text}");
        assert!(!text.contains("Nothing matches."), "filtered to nothing:\n{text}");
    }

    #[test]
    fn model_picker_finds_signed_in_programs_by_name_and_model_in_80x24() {
        let mut offers = Vec::new();
        offers.extend(crate::front::programs::offers_for(
            eva_programs::Agent::Antigravity,
            &[eva_programs::ProgramModel {
                id: "gemini-4-carbon".into(),
                label: "Gemini 4 Carbon".into(),
                resolved: String::new(),
                efforts: vec!["low".into(), "medium".into(), "high".into()],
                default_effort: "medium".into(),
                context: None,
            }],
        ));
        offers.extend(crate::front::programs::offers_for(
            eva_programs::Agent::Claude,
            &eva_programs::probe::claude_models(),
        ));
        assert_eq!(pick(&offers, "antigravity").unwrap().unwrap().program, "agy");
        assert_eq!(pick(&offers, "opus").unwrap().unwrap().program, "claude");
        let claude_hits = matches(&offers, "claude");
        assert_eq!(claude_hits.len(), 4);
        // The narrow table displays the level the selection will send.
        let table = Table {
            title: "Model from your next message".into(),
            rows: rows(&offers, false),
            between: Some(2),
            gives_way: vec![4, 5, 3],
            ..Table::default()
        };
        let rendered = table.view(80, 12).iter().map(|l| l.plain()).collect::<Vec<_>>().join("\n");
        assert!(rendered.contains("Gemini 4 Carbon"), "{rendered}");
        assert!(rendered.contains("Antigravity"), "{rendered}");
        assert!(rendered.contains("Claude Code"), "{rendered}");
        let agy_line = rendered.lines().find(|l| l.contains("Gemini 4 Carbon")).unwrap();
        assert!(agy_line.contains("‹ high ›"), "{agy_line}");
        let claude_line = rendered.lines().find(|l| l.contains("Opus")).unwrap();
        assert!(claude_line.contains("‹ high ›"), "{claude_line}");
        // "Found so far:" formatting names the program alongside its model.
        let summary = format_found(&offers[0]);
        assert_eq!(summary, ("Gemini 4 Carbon · Antigravity".into(), "your plan".into()));
    }

    #[test]
    fn model_override_on_saved_chat_keeps_saved_place_and_key_distinctness() {
        let asked = Chosen::of_args(&args(&["--model", "demo-small"])).unwrap();
        assert!(!asked.has_place());

        let plan = Chosen {
            account: "vp_0123456789abcdef0123456789abcdef".into(),
            provider: "chatgpt".into(),
            model: "demo-large".into(),
            effort: "high".into(),
            ..Chosen::default()
        };
        let on_plan = asked.on_saved(&plan);
        assert_eq!(on_plan.account, plan.account);
        assert_eq!(on_plan.provider, "chatgpt");
        assert_eq!(on_plan.model, "demo-small");
        assert_eq!(on_plan.effort, "high");
        assert!(on_plan.lane.is_empty() && on_plan.server.is_empty());

        let keyed_a = Chosen {
            server: "https://models.example.com/v1".into(),
            key_env: "DEMO_KEY_A".into(),
            model: "demo-large".into(),
            ..Chosen::default()
        };
        let keyed_b = Chosen { key_env: "DEMO_KEY_B".into(), ..keyed_a.clone() };
        assert!(!keyed_a.same(&keyed_b), "distinct key_env on the same server must not look identical");
        let on_server = asked.on_saved(&keyed_a);
        assert_eq!((on_server.server.as_str(), on_server.key_env.as_str(), on_server.model.as_str()), ("https://models.example.com/v1", "DEMO_KEY_A", "demo-small"));

        let with_thinking = Chosen::of_args(&args(&["--model", "demo-small", "--thinking", "low"])).unwrap();
        assert_eq!(with_thinking.on_saved(&plan).effort, "low");
    }

    #[test]
    fn first_screen_env_service_account_requires_recorded_expiry_and_no_working_durable_choice() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let sa = home.join("sa.json");
        let secret = "sample-account-value-for-model-picker-must-never-appear";
        std::fs::write(
            &sa,
            format!(r#"{{"type":"service_account","project_id":"demo-models-proj","private_key":"{secret}"}}"#),
        )
        .unwrap();
        let env_path = Some("~/sa.json");
        let bare_provider = Chosen { provider: "vertex".into(), model: "gemini-4-neon".into(), ..Chosen::default() };

        // 1. Mere lack of a sign-in (no recorded expiry) never triggers the first-screen offer.
        assert!(!google_signin_expired_unoffered(&data_dir));
        assert!(!should_offer_env_service_account_at_start(&data_dir, Some(&bare_provider), env_path, &home));
        assert!(!should_offer_env_service_account_at_start(&data_dir, None, env_path, &home));

        // 2. Recording proven expiry writes only a bounded literal with no paths, project IDs, or secrets.
        note_google_signin_expired(&data_dir);
        let raw = std::fs::read_to_string(google_signin_state_path(&data_dir)).unwrap();
        assert_eq!(raw.trim(), "expired");
        assert!(!raw.contains("sa.json") && !raw.contains("demo-models-proj") && !raw.contains(secret));
        assert!(should_offer_env_service_account_at_start(&data_dir, Some(&bare_provider), env_path, &home));
        assert!(should_offer_env_service_account_at_start(&data_dir, None, env_path, &home));

        // 3. Invalid, projectless, or missing env service account never triggers the offer.
        let wrong = home.join("wrong.json");
        std::fs::write(&wrong, r#"{"type":"authorized_user"}"#).unwrap();
        let no_proj = home.join("no-proj.json");
        std::fs::write(&no_proj, r#"{"type":"service_account","private_key":"made-up"}"#).unwrap();
        assert!(!should_offer_env_service_account_at_start(&data_dir, Some(&bare_provider), None, &home));
        assert!(!should_offer_env_service_account_at_start(&data_dir, Some(&bare_provider), Some("~/wrong.json"), &home));
        assert!(!should_offer_env_service_account_at_start(&data_dir, Some(&bare_provider), Some("~/no-proj.json"), &home));

        // 4. Non-Google startup choice (e.g., working local server lane) suppresses the offer.
        std::fs::write(
            data_dir.join("eva.toml"),
            "[[lanes]]\nid = \"home-1\"\nkind = \"openai\"\nenabled = true\nbase_url = \"http://127.0.0.1:8080/v1\"\nmodel = \"demo-32b\"\n\
             [[lanes]]\nid = \"adc\"\nkind = \"vertex\"\nenabled = true\nproject_id = \"demo-models-proj\"\nmodel = \"gemini-4-neon\"\n",
        )
        .unwrap();
        let local = Chosen { lane: "home-1".into(), model: "demo-32b".into(), ..Chosen::default() };
        let adc = Chosen { lane: "adc".into(), model: "gemini-4-neon".into(), ..Chosen::default() };
        assert!(!should_offer_env_service_account_at_start(&data_dir, Some(&local), env_path, &home));
        assert!(should_offer_env_service_account_at_start(&data_dir, Some(&adc), env_path, &home));

        // 5. Working durable Vertex lane (valid key file, valid SA file, set env/secret, or eva.db key) suppresses the offer.
        let key_file = home.join("good.key");
        std::fs::write(&key_file, "made-up-vertex-key-123\n").unwrap();
        std::fs::write(
            data_dir.join("eva.toml"),
            "[[lanes]]\nid = \"g-key\"\nkind = \"vertex\"\nenabled = true\nmodel = \"gemini-4-neon\"\napi_key_file = \"~/good.key\"\n\
             [[lanes]]\nid = \"adc\"\nkind = \"vertex\"\nenabled = true\nproject_id = \"demo-models-proj\"\nmodel = \"gemini-4-neon\"\n",
        )
        .unwrap();
        assert!(!should_offer_env_service_account_at_start(&data_dir, Some(&adc), env_path, &home));

        // Broken key file is not a working durable choice, so bare ADC still offers.
        std::fs::write(
            data_dir.join("eva.toml"),
            "[[lanes]]\nid = \"g-broken\"\nkind = \"vertex\"\nenabled = true\nmodel = \"gemini-4-neon\"\napi_key_file = \"~/missing.key\"\n\
             [[lanes]]\nid = \"adc\"\nkind = \"vertex\"\nenabled = true\nproject_id = \"demo-models-proj\"\nmodel = \"gemini-4-neon\"\n",
        )
        .unwrap();
        assert!(should_offer_env_service_account_at_start(&data_dir, Some(&adc), env_path, &home));

        // Saved Vertex API key in eva.db is a working durable choice and suppresses the offer.
        let db_data = tmp.path().join("data-db");
        std::fs::create_dir_all(&db_data).unwrap();
        note_google_signin_expired(&db_data);
        super::super::google::tests::save(&db_data, &[("adc_1", "", "gemini-4-neon", "high")]);
        assert!(!should_offer_env_service_account_at_start(&db_data, Some(&bare_provider), env_path, &home));

        // 6. Declining prevents re-asking even if expiration is observed again, until cleared.
        mark_google_signin_offer_declined(&data_dir);
        assert!(!should_offer_env_service_account_at_start(&data_dir, Some(&adc), env_path, &home));
        note_google_signin_expired(&data_dir);
        assert!(!should_offer_env_service_account_at_start(&data_dir, Some(&adc), env_path, &home));
        clear_google_signin_expired(&data_dir);
        assert!(!google_signin_state_path(&data_dir).exists());
        note_google_signin_expired(&data_dir);
        assert!(should_offer_env_service_account_at_start(&data_dir, Some(&adc), env_path, &home));
    }

    #[test]
    fn service_account_headers_and_distinct_file_lanes_stay_private_and_separate() {
        let data = data(
            "\
[[lanes]]
id = \"sa-a\"
kind = \"vertex\"
enabled = true
project_id = \"demo-sa-proj-a\"
model = \"gemini-4-neon\"
credentials_file = \"~/keys/sa-a.json\"

[[lanes]]
id = \"sa-b\"
kind = \"vertex\"
enabled = true
project_id = \"demo-sa-proj-b\"
model = \"gemini-4-carbon\"
credentials_file = \"~/keys/sa-b.json\"

[[lanes]]
id = \"key-a\"
kind = \"vertex\"
enabled = true
model = \"gemini-4-neon\"
api_key_file = \"~/keys/key-a.txt\"
",
        );

        let sa_chosen = Chosen {
            lane: "sa-a".into(),
            project: "demo-sa-proj-a".into(),
            model: "gemini-4-neon".into(),
            ..Chosen::default()
        };
        let dbg = format!("{sa_chosen:?}");
        assert!(!dbg.contains("demo-sa-proj-a"), "Chosen Debug leaked project: {dbg}");

        let (model, header) = sa_chosen.session_header(data.path()).expect("sa header");
        assert_eq!(model, "vertex:gemini-4-neon");
        assert_eq!(header.get("sign_in").map(String::as_str), Some(crate::harness_cmd::BY_SERVICE_ACCOUNT));
        assert_eq!(header.get("lane").map(String::as_str), Some("sa-a"));
        assert!(!header.contains_key("project"));
        let serialized = serde_json::to_string(&header).unwrap();
        assert!(!serialized.contains("sa-a.json") && !serialized.contains("demo-sa-proj-a"), "{serialized}");

        let (_, key_header) = Chosen { lane: "key-a".into(), ..Chosen::default() }
            .session_header(data.path())
            .expect("key header");
        assert_eq!(key_header.get("sign_in").map(String::as_str), Some(crate::harness_cmd::BY_KEY));

        // Distinct service-account files stay separate in the picker and each offers its Gemini models.
        let offers = known_with(data.path(), &Last::default(), None, None);
        let sa_a_models: Vec<_> = offers.iter().filter(|o| o.chosen.lane == "sa-a").map(|o| (o.model_id(), o.place.as_str())).collect();
        let sa_b_models: Vec<_> = offers.iter().filter(|o| o.chosen.lane == "sa-b").map(|o| (o.model_id(), o.place.as_str())).collect();
        assert_eq!(sa_a_models.len(), eva_model_vertex::GEMINI_CHOICES.len(), "{sa_a_models:?}");
        assert_eq!(sa_b_models.len(), eva_model_vertex::GEMINI_CHOICES.len(), "{sa_b_models:?}");
        assert!(sa_a_models.iter().all(|(_, p)| *p == "Vertex AI, service account"));
        assert!(sa_b_models.iter().all(|(_, p)| *p == "Vertex AI, service account"));
    }

    // eva_turns keeps its model facts for the life of the process. Give each fake
    // OpenRouter catalog a process of its own so it cannot change the sign-in tests.
    fn own_catalog_process() -> bool {
        const CHILD: &str = "EVA_TEST_OPENROUTER_CATALOG";
        let thread = std::thread::current();
        let name = thread.name().expect("named test");
        if std::env::var(CHILD).as_deref() == Ok(name) {
            return true;
        }
        let home = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name])
            .env(CHILD, name)
            .env("EVA_HOME", home.path())
            .env("USERPROFILE", home.path())
            .env("EVA_NO_FIXED_PATHS", "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && text.contains("1 passed"), "{text}\n{}", String::from_utf8_lossy(&output.stderr));
        false
    }

    fn write_openrouter_facts(data: &Path, models: serde_json::Value) {
        let payload = serde_json::json!({
            "https://openrouter.ai/api": {
                "listed_at": 1_800_000_000u64,
                "models": models,
            }
        });
        std::fs::write(data.join(eva_turns::MODEL_FACTS_FILENAME), payload.to_string()).unwrap();
        eva_turns::keep_facts_in(data);
    }

    fn demo_openrouter_catalog() -> serde_json::Value {
        serde_json::json!({
            "demo/demo-v4.1-flash-1214": {
                "context": 131072,
                "efforts": ["low", "medium", "high"],
                "default_effort": "medium",
                "input_price": 0.15,
                "output_price": 0.60
            },
            "demo/demo-dated-20261214": {
                "context": 65536,
                "input_price": 0.50,
                "output_price": 1.50
            },
            "demo/free-variant:free": {
                "context": 65536,
                "input_price": 0.0,
                "output_price": 0.0
            },
            "demo/zero-only": {
                "context": 65536,
                "input_price": 0.0,
                "output_price": 0.0
            },
            "demo/tee-only:tee": {
                "context": 65536,
                "input_price": 0.50,
                "output_price": 1.50
            },
            "demo/demo-embed-large": {
                "context": 8192,
                "input_price": 0.05,
                "output_price": 0.05
            },
            "demo/demo-image-1": {
                "context": 8192,
                "input_price": 0.20,
                "output_price": 0.20
            },
            "openrouter/free": {
                "context": 65536
            }
        })
    }

    #[test]
    fn openrouter_nitro_validation_checks_canonical_address_and_colon_free_chat_bases() {
        assert!(is_openrouter("https://openrouter.ai/api/v1"));
        assert!(is_openrouter("https://openrouter.ai/api/v1/"));
        assert!(is_openrouter("  HTTPS://OpenRouter.ai/api/v1/ "));
        for bad in [
            "http://openrouter.ai/api/v1",
            "https://openrouter.ai/api/v1//",
            "https://openrouter.ai/api/v2",
            "https://openrouter.ai/api/v1/chat",
            "https://openrouter.ai.example.com/api/v1",
            "https://evil-openrouter.ai/api/v1",
            "https://user@openrouter.ai/api/v1",
            "https://openrouter.ai:443/api/v1",
            "https://openrouter.ai/api/v1?x=1",
            "https://api.openai.com/v1",
            "http://127.0.0.1:8080/v1",
        ] {
            assert!(!is_openrouter(bad), "lookalike or non-canonical endpoint accepted: {bad}");
        }

        assert_eq!(nitro_base("demo/demo-v4.1-flash-1214:nitro"), Some("demo/demo-v4.1-flash-1214"));
        for bad in [
            "",
            ":nitro",
            "demo/demo-v4.1-flash-1214",
            "demo/demo-v4.1-flash-1214:free",
            "demo/demo-v4.1-flash-1214:tee",
            "demo/demo-v4.1-flash-1214:free:nitro",
            "demo/demo-v4.1-flash-1214:nitro:nitro",
            "demo/demo-v4.1-flash-1214:nitro:free",
            "demo/demo-embed-large:nitro",
            "demo/demo-image-1:nitro",
            "openrouter/free:nitro",
            "demo/with space:nitro",
        ] {
            assert_eq!(nitro_base(bad), None, "invalid nitro model accepted: {bad}");
        }
    }

    #[test]
    fn openrouter_nitro_choose_find_and_ordinary_lookups() {
        if !own_catalog_process() {
            return;
        }
        let data = data(
            r#"
[[lanes]]
id = "or-main"
label = "OpenRouter"
kind = "openai"
enabled = true
base_url = "https://openrouter.ai/api/v1/"
model = "demo/custom-configured"
api_key_env = "DEMO_OR_KEY"

[[lanes]]
id = "lookalike"
label = "Lookalike"
kind = "openai"
enabled = true
base_url = "https://openrouter.ai.example.com/v1"
model = "demo/lookalike-chat"
api_key_env = "DEMO_OTHER_KEY"
"#,
        );
        write_openrouter_facts(data.path(), demo_openrouter_catalog());

        // Ordinary known() list never permanently doubles the catalogue with :nitro offers.
        let base_offers = known(data.path(), &Last::default(), None);
        assert!(base_offers.iter().all(|o| !o.model_id().ends_with(":nitro")), "ordinary list must not synthesize :nitro");
        assert!(with_nitro_offers(&base_offers, "flash").iter().all(|o| !o.model_id().ends_with(":nitro")));
        assert!(with_nitro_offers(&base_offers, "openrouter").iter().all(|o| !o.model_id().ends_with(":nitro")));

        // Explicit Nitro search synthesizes valid colon-free chat bases only (listed + configured on OpenRouter).
        let nitro_view = with_nitro_offers(&base_offers, "nitro");
        let nitro_models: Vec<&str> = nitro_view
            .iter()
            .filter(|o| o.model_id().ends_with(":nitro"))
            .map(Offer::model_id)
            .collect();
        assert!(nitro_models.contains(&"demo/demo-v4.1-flash-1214:nitro"), "{nitro_models:?}");
        assert!(nitro_models.contains(&"demo/demo-dated-20261214:nitro"), "{nitro_models:?}");
        assert!(nitro_models.contains(&"demo/custom-configured:nitro"), "{nitro_models:?}");
        for forbidden in [
            "demo/demo-dated:nitro",
            "demo/free-variant:nitro",
            "demo/free-variant:free:nitro",
            "demo/zero-only:nitro",
            "demo/tee-only:nitro",
            "demo/tee-only:tee:nitro",
            "demo/demo-embed-large:nitro",
            "demo/demo-image-1:nitro",
            "openrouter/free:nitro",
            "demo/lookalike-chat:nitro",
        ] {
            assert!(!nitro_models.contains(&forbidden), "forbidden nitro model synthesized: {forbidden}");
        }

        // Price never claims base price or free; detail notes priority and possible higher cost; room & full ID preserved.
        let flash_nitro = nitro_view
            .iter()
            .find(|o| o.model_id() == "demo/demo-v4.1-flash-1214:nitro")
            .unwrap();
        assert_eq!(flash_nitro.chosen.model, "demo/demo-v4.1-flash-1214:nitro");
        assert_eq!(flash_nitro.chosen.lane, "or-main");
        assert_eq!(flash_nitro.room, "room 131k");
        assert_eq!(flash_nitro.price, NITRO_PRICE);
        assert!(!flash_nitro.price.contains("$0.15") && !flash_nitro.price.contains("free"));
        assert!(flash_nitro.detail.contains("priority") && flash_nitro.detail.contains("may cost more"));
        assert!(flash_nitro.row().also.contains("demo/demo-v4.1-flash-1214:nitro"));

        // Typed /model <exact> and with effort.
        let (mut screen, _) = eva_tui::testing::Reader::sit((100, 24), vec![]);
        let exact = choose(&mut screen, data.path(), None, "Model", "demo/demo-v4.1-flash-1214:nitro")
            .unwrap()
            .unwrap();
        assert_eq!((exact.lane.as_str(), exact.model.as_str(), exact.effort.as_str()), ("or-main", "demo/demo-v4.1-flash-1214:nitro", ""));
        let with_effort = choose(&mut screen, data.path(), None, "Model", "demo/demo-v4.1-flash-1214:nitro medium")
            .unwrap()
            .unwrap();
        assert_eq!((with_effort.lane.as_str(), with_effort.model.as_str(), with_effort.effort.as_str()), ("or-main", "demo/demo-v4.1-flash-1214:nitro", "medium"));

        // -m via find().
        let via_find = find(data.path(), "demo/demo-v4.1-flash-1214:nitro").unwrap();
        assert_eq!((via_find.lane.as_str(), via_find.model.as_str()), ("or-main", "demo/demo-v4.1-flash-1214:nitro"));
        for bad in [
            "demo/unknown-model:nitro",
            "demo/demo-dated:nitro",
            "demo/free-variant:nitro",
            "demo/free-variant:free:nitro",
            "demo/zero-only:nitro",
            "demo/tee-only:nitro",
            "demo/demo-embed-large:nitro",
            "demo/lookalike-chat:nitro",
            "demo/demo-v4.1-flash-1214:nitro:free",
        ] {
            assert!(find(data.path(), bad).is_err(), "find() must reject {bad}");
        }
    }

    #[test]
    fn openrouter_nitro_interactive_picker_pasting_post_login_and_secret_protection() {
        if !own_catalog_process() {
            return;
        }
        let data = data(
            r#"
[[lanes]]
id = "or-main"
label = "OpenRouter"
kind = "openai"
enabled = true
base_url = "https://openrouter.ai/api/v1"
model = "demo/base-chat"
api_key_env = "DEMO_OR_KEY"
"#,
        );
        write_openrouter_facts(data.path(), demo_openrouter_catalog());

        // Confirm the synthetic full ID actually triggers the shared looks_like_key heuristic (never relaxed!).
        let long_nitro = "demo/demo-v4.1-flash-1214:nitro";
        assert!(eva_plugins::sign_ins::looks_like_key(long_nitro), "shared heuristic must remain unchanged");
        let example_key = format!("sk-or-v1-{}", "0".repeat(22));
        assert!(eva_plugins::sign_ins::looks_like_key(&example_key));
        assert!(eva_plugins::sign_ins::looks_like_key("0123456789abcdef0123456789abcdef"));

        // Pasting the exact validated 31-char Nitro ID into interactive /model unmasks it and selects the row.
        let (mut screen, paper) = eva_tui::testing::Reader::sit(
            (100, 24),
            vec![
                ("Model", vec![eva_tui::Event::Paste(long_nitro.into())]),
                ("demo-v4.1-flash-1214:nitro", vec![eva_tui::testing::press(eva_tui::KeyCode::Enter)]),
            ],
        );
        let picked = choose(&mut screen, data.path(), None, "Model", "").unwrap().unwrap();
        screen.close().unwrap();
        assert_eq!((picked.lane.as_str(), picked.model.as_str()), ("or-main", long_nitro));
        assert_eq!(picked.effort, "high");
        assert!(!paper.text().contains("31 characters"), "validated exact model must not be masked:\n{}", paper.text());

        // Pasting exact Nitro ID with effort selects it at that effort.
        let (mut screen, _) = eva_tui::testing::Reader::sit(
            (100, 24),
            vec![
                ("Model", vec![eva_tui::Event::Paste(format!("{long_nitro} high"))]),
                ("‹ high ›", vec![eva_tui::testing::press(eva_tui::KeyCode::Enter)]),
            ],
        );
        let picked_effort = choose(&mut screen, data.path(), None, "Model", "").unwrap().unwrap();
        screen.close().unwrap();
        assert_eq!((picked_effort.lane.as_str(), picked_effort.model.as_str(), picked_effort.effort.as_str()), ("or-main", long_nitro, "high"));

        // Typing "nitro" shows Nitro rows; Esc clears the search and returns to the ordinary non-Nitro list.
        let (mut screen, paper) = eva_tui::testing::Reader::sit(
            (100, 24),
            vec![
                ("Model", "nitro".chars().map(eva_tui::testing::key).collect()),
                ("may cost more", vec![eva_tui::testing::press(eva_tui::KeyCode::Esc)]),
                ("Esc closes", vec![eva_tui::testing::press(eva_tui::KeyCode::Enter)]),
            ],
        );
        let cleared = choose(&mut screen, data.path(), None, "Model", "").unwrap().unwrap();
        screen.close().unwrap();
        assert_eq!(cleared.lane, "or-main");
        assert!(cleared.model.is_empty(), "clearing nitro search must return to ordinary list: {cleared:?}");
        assert!(paper.text().contains("priority"), "nitro detail should appear while filtered:\n{}", paper.text());

        // Post-login SHOW filter ("openrouter *") shows ordinary OpenRouter models first, and typing " nitro" reveals Nitro rows.
        let type_nitro: Vec<eva_tui::Event> = " nitro".chars().map(eva_tui::testing::key).collect();
        let (mut screen, paper) = eva_tui::testing::Reader::sit(
            (100, 24),
            vec![
                ("Find: openrouter", type_nitro),
                ("may cost more", vec![eva_tui::testing::press(eva_tui::KeyCode::Enter)]),
            ],
        );
        let post_login = choose(&mut screen, data.path(), None, "Model", &format!("openrouter{SHOW}"))
            .unwrap()
            .unwrap();
        screen.close().unwrap();
        assert!(post_login.model.ends_with(":nitro"), "post-login nitro search should pick a :nitro model: {post_login:?}");
        assert!(paper.text().contains("priority"), "rendered detail should note priority:\n{}", paper.text());

        // Unknown long strings and key prefixes are NEVER exempted from secret detection.
        let resolved = with_nitro_offers(&known(data.path(), &Last::default(), None), long_nitro);
        assert!(is_exact_validated_model(&resolved, long_nitro, false));
        assert!(!is_exact_validated_model(&resolved, "demo/unknown-v4.1-flash-1214:nitro", false));
        assert!(!is_exact_validated_model(&resolved, &example_key, false));
        assert!(!is_exact_validated_model(&resolved, "0123456789abcdef0123456789abcdef", false));
    }

    #[test]
    fn openrouter_nitro_preserves_multi_account_identity_and_blocks_cross_account_shadowing() {
        if !own_catalog_process() {
            return;
        }
        let dir = data(
            r#"
[[lanes]]
id = "or-work"
label = "Work"
kind = "openai"
enabled = true
base_url = "https://openrouter.ai/api/v1"
model = "demo/work-only"
api_key_env = "DEMO_OR_WORK_KEY"

[[lanes]]
id = "or-personal"
label = "Personal"
kind = "openai"
enabled = true
base_url = "https://openrouter.ai/api/v1"
model = "demo/personal-only"
api_key_env = "DEMO_OR_PERSONAL_KEY"
"#,
        );
        write_openrouter_facts(dir.path(), demo_openrouter_catalog());

        // Even when or-work used demo/demo-v4.1-flash-1214:nitro recently (making it a non-rare row),
        // or-personal keeps its own candidate and neither silently wins across accounts.
        let recent = Chosen {
            lane: "or-work".into(),
            model: "demo/demo-v4.1-flash-1214:nitro".into(),
            name: "demo-v4.1-flash-1214:nitro".into(),
            effort: "low".into(),
            ..Chosen::default()
        };
        let mut last = Last::default();
        last.chose(Path::new("/home/user/demo-repo"), &recent, 10);
        let offers = known(dir.path(), &last, Some(&recent));
        let nitro_view = with_nitro_offers(&offers, "demo/demo-v4.1-flash-1214:nitro");

        let flash_rows: Vec<&Offer> = nitro_view
            .iter()
            .filter(|o| o.model_id() == "demo/demo-v4.1-flash-1214:nitro")
            .collect();
        assert_eq!(flash_rows.len(), 2, "each distinct credential must keep its own Nitro candidate: {flash_rows:?}");
        assert_ne!(flash_rows[0].place, flash_rows[1].place, "account labels must be distinguishable");
        assert!(flash_rows.iter().any(|o| o.chosen.lane == "or-work" && o.place.contains("Work")));
        assert!(flash_rows.iter().any(|o| o.chosen.lane == "or-personal" && o.place.contains("Personal")));

        // Ambiguous lookup does NOT let the recent common row silently win across accounts.
        assert_eq!(by_words(&offers, "demo/demo-v4.1-flash-1214:nitro"), None);
        let err = pick(&offers, "demo/demo-v4.1-flash-1214:nitro").unwrap_err();
        assert!(err.contains("Work") && err.contains("Personal"), "ambiguity error must name accounts: {err}");

        // Qualifying by account selects the requested account unambiguously with effort.
        let picked = by_words(&offers, "demo/demo-v4.1-flash-1214:nitro Personal high").unwrap();
        assert_eq!((picked.lane.as_str(), picked.model.as_str(), picked.effort.as_str()), ("or-personal", "demo/demo-v4.1-flash-1214:nitro", "high"));

        // Account-configured models never leak to the other account.
        let work_only: Vec<String> = with_nitro_offers(&offers, "work-only:nitro")
            .into_iter()
            .filter(|o| o.model_id() == "demo/work-only:nitro")
            .map(|o| o.chosen.lane)
            .collect();
        assert_eq!(work_only, ["or-work"]);
        let personal_only: Vec<String> = with_nitro_offers(&offers, "personal-only:nitro")
            .into_iter()
            .filter(|o| o.model_id() == "demo/personal-only:nitro")
            .map(|o| o.chosen.lane)
            .collect();
        assert_eq!(personal_only, ["or-personal"]);

        // Interactive /model with ambiguous exact Nitro ID opens picker with both accounts unmasked so user picks one.
        let (mut screen, paper) = eva_tui::testing::Reader::sit(
            (100, 24),
            vec![(
                "openrouter.ai · Personal",
                vec![eva_tui::testing::press(eva_tui::KeyCode::Down), eva_tui::testing::press(eva_tui::KeyCode::Enter)],
            )],
        );
        let chosen_second = choose(&mut screen, dir.path(), Some(&recent), "Model", "demo/demo-v4.1-flash-1214:nitro")
            .unwrap()
            .unwrap();
        screen.close().unwrap();
        assert_eq!((chosen_second.lane.as_str(), chosen_second.model.as_str()), ("or-personal", "demo/demo-v4.1-flash-1214:nitro"));
        assert!(!paper.text().contains("31 characters"), "exact ambiguous nitro model must stay unmasked:\n{}", paper.text());

        // Two saved models sharing ONE credential (same vault_slot) stay deduplicated as one account.
        let shared = data("");
        super::super::accounts::tests::save(
            shared.path(),
            serde_json::json!([{"id": "acct-1", "label": "Solo", "provider": "openrouter", "base_url": "https://openrouter.ai/api/v1", "model": "demo/demo-v4.1-flash-1214", "vault_slot": "lane:acct-1"}]),
            serde_json::json!([{"id": "acct-1-b", "account_id": "acct-1", "label": "Extra", "model": "demo/extra-chat"}]),
        );
        write_openrouter_facts(shared.path(), demo_openrouter_catalog());
        let shared_offers = known(shared.path(), &Last::default(), None);
        let shared_nitro: Vec<Offer> = with_nitro_offers(&shared_offers, "nitro")
            .into_iter()
            .filter(|o| o.model_id() == "demo/demo-v4.1-flash-1214:nitro")
            .collect();
        assert_eq!(shared_nitro.len(), 1, "same credential must not duplicate Nitro offers");
        assert_eq!(shared_nitro[0].place, "openrouter.ai");
    }

    #[test]
    fn openrouter_nitro_models_at_and_persistence_preserve_suffix_and_identity() {
        if !own_catalog_process() {
            return;
        }
        let data = data(
            r#"
[[lanes]]
id = "or-main"
label = "OpenRouter"
kind = "openai"
enabled = true
base_url = "https://openrouter.ai/api/v1"
model = "demo/base-chat"
api_key_env = "DEMO_OR_KEY"
"#,
        );
        write_openrouter_facts(data.path(), demo_openrouter_catalog());

        // models_at (of_server) for canonical OpenRouter preserves server + key_env; lookalike synthesizes nothing.
        let probed = vec![
            eva_endpoints::ModelInfo { id: "demo/demo-v4.1-flash-1214".into(), context: Some(131_072), loaded: None },
            eva_endpoints::ModelInfo { id: "demo/free-only:free".into(), context: Some(65_536), loaded: None },
            eva_endpoints::ModelInfo { id: "demo/demo-embed-large".into(), context: Some(8_192), loaded: None },
        ];
        let env_place = Chosen { server: OPENROUTER.address.into(), key_env: "OPENROUTER_API_KEY".into(), ..Chosen::default() };
        let discovered = of_server(OPENROUTER.address, &probed, &env_place);
        let env_nitro = by_words(&discovered, "demo/demo-v4.1-flash-1214:nitro high").unwrap();
        assert_eq!(
            (env_nitro.lane.as_str(), env_nitro.server.as_str(), env_nitro.key_env.as_str(), env_nitro.model.as_str(), env_nitro.effort.as_str()),
            ("", OPENROUTER.address, "OPENROUTER_API_KEY", "demo/demo-v4.1-flash-1214:nitro", "high"),
        );
        assert_eq!(by_words(&discovered, "demo/free-only:nitro"), None);
        let lookalike = of_server("https://openrouter.ai.example.com/api/v1", &probed, &env_place);
        assert_eq!(by_words(&lookalike, "demo/demo-v4.1-flash-1214:nitro"), None);

        // Save/restore via Last, session_header/of_header, Chosen::args, and next-launch known() all preserve :nitro.
        let folder = Path::new("/home/user/demo-repo");
        let lane_nitro = Chosen {
            lane: "or-main".into(),
            model: "demo/demo-v4.1-flash-1214:nitro".into(),
            name: "demo-v4.1-flash-1214:nitro".into(),
            effort: "high".into(),
            ..Chosen::default()
        };
        let mut last = Last::default();
        last.chose(folder, &lane_nitro, 42);
        let roundtrip = Last::of(Some(&serde_json::to_string(&last).unwrap()));
        let restored = at_start(data.path(), folder, &roundtrip, &args(&[])).unwrap();
        assert_eq!(
            (restored.lane.as_str(), restored.model.as_str(), restored.effort.as_str()),
            ("or-main", "demo/demo-v4.1-flash-1214:nitro", "high"),
        );

        let cli_args = restored.args(&args(&[]));
        assert_eq!(
            (cli_args.lane.as_deref(), cli_args.model.as_deref(), cli_args.thinking.as_deref()),
            (Some("or-main"), Some("demo/demo-v4.1-flash-1214:nitro"), Some("high")),
        );

        let (hdr_model, hdr_settings) = restored.session_header(data.path()).unwrap();
        let decoded = named(Chosen::of_header(&hdr_model, &hdr_settings).unwrap(), data.path());
        assert_eq!(
            (decoded.lane.as_str(), decoded.model.as_str(), decoded.name.as_str(), decoded.effort.as_str()),
            ("or-main", "demo/demo-v4.1-flash-1214:nitro", "demo-v4.1-flash-1214:nitro", "high"),
        );

        // On next launch, the restored :nitro row avoids base price claims and preserves room & levels.
        let next_offers = known(data.path(), &roundtrip, Some(&restored));
        assert_eq!(next_offers[0].chosen.model, "demo/demo-v4.1-flash-1214:nitro");
        assert_eq!(next_offers[0].price, NITRO_PRICE);
        assert!(next_offers[0].detail.contains("priority"));
        assert_eq!(next_offers[0].room, "room 131k");

        // Same persistence check for server + key_env Nitro choice.
        let (env_hdr_model, env_hdr_settings) = env_nitro.session_header(data.path()).unwrap();
        let env_decoded = Chosen::of_header(&env_hdr_model, &env_hdr_settings).unwrap();
        assert_eq!(
            (env_decoded.server.as_str(), env_decoded.key_env.as_str(), env_decoded.model.as_str(), env_decoded.effort.as_str()),
            (OPENROUTER.address, "OPENROUTER_API_KEY", "demo/demo-v4.1-flash-1214:nitro", "high"),
        );
        let env_args = env_nitro.args(&args(&[]));
        assert_eq!(
            (env_args.server.as_deref(), env_args.key_env.as_deref(), env_args.model.as_deref(), env_args.thinking.as_deref()),
            (Some(OPENROUTER.address), Some("OPENROUTER_API_KEY"), Some("demo/demo-v4.1-flash-1214:nitro"), Some("high")),
        );
    }
}

//! What a provider says it serves, in one shape for every kind of account.
//! Nothing here runs because a page opened: [`super::refresh`] calls it when a person asks, or when
//! the model menu is opened and the saved list is older than a day.
use super::super::openrouter_catalog;
use super::super::shared::valid_model;
use crate::local::SharedProviderRecord;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_MODELS: usize = 2048;
/// A list longer than this starts with a few models switched on instead of all.
pub(super) const LONG: usize = 40;
pub(super) const NO_LIST: &str = "This service did not send a list of models. The last list is kept.";

/// One model as the provider describes it. What it did not say stays empty and is not guessed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Listed {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) efforts: Vec<String>,
    pub(super) default_effort: String,
    pub(super) context: Option<u64>,
    pub(super) tools: Option<bool>,
    pub(super) images: Option<bool>,
    pub(super) video: Option<bool>,
    pub(super) input: Option<f64>,
    pub(super) output: Option<f64>,
    /// Part of the first choice of a long list.
    pub(super) suggested: bool,
}

impl Listed {
    pub(super) fn free(&self) -> bool {
        crate::local::is_free_model(&self.id) || (self.input == Some(0.) && self.output == Some(0.))
    }

    /// Fill in what this row leaves open. What it says itself counts.
    pub(super) fn complete(&mut self, more: &Self) {
        if self.efforts.is_empty() {
            self.efforts.clone_from(&more.efforts);
        }
        if self.default_effort.is_empty() {
            self.default_effort.clone_from(&more.default_effort);
        }
        self.context = self.context.or(more.context);
        self.images = self.images.or(more.images);
        self.video = self.video.or(more.video);
    }
}

/// The network. Tests put their own lists here.
pub(super) trait Services: Send + Sync {
    fn openrouter(&self) -> Result<Vec<Listed>, &'static str>;
    fn models(&self, base: &str, key: &str) -> Result<Vec<Listed>, &'static str>;
    /// One small request that proves that this account may use this model.
    fn try_model(&self, rec: &SharedProviderRecord, key: &str) -> Result<(), String>;
}

pub(super) struct Real;

const ANTHROPIC: &str = "https://api.anthropic.com/v1";

/// Where the list of the service at `base` is. Anthropic sends 20 models when nobody asks for more.
pub(super) fn list_address(base: &str) -> String {
    format!("{base}/models{}", if base == ANTHROPIC { "?limit=1000" } else { "" })
}

impl Services for Real {
    fn openrouter(&self) -> Result<Vec<Listed>, &'static str> {
        openrouter_catalog::fetch().map(from_openrouter).ok_or(NO_LIST)
    }

    fn models(&self, base: &str, key: &str) -> Result<Vec<Listed>, &'static str> {
        let own = eva_router::is_own_server(base);
        let mut request = ureq::AgentBuilder::new()
            .redirects(0)
            // A key never leaves over plain HTTP, except to a server on this computer or network
            // that the person saved with that address.
            .https_only(!own)
            .try_proxy_from_env(false)
            .timeout(Duration::from_secs(if own { 4 } else { 12 }))
            .build()
            .get(&list_address(base))
            .set("Accept", "application/json");
        if !key.is_empty() {
            request = if base == ANTHROPIC {
                request.set("x-api-key", key).set("anthropic-version", "2023-06-01")
            } else {
                request.set("Authorization", &format!("Bearer {key}"))
            };
        }
        match request.call() {
            Ok(reply) if reply.status() == 200 => {
                let body = read(reply.into_reader()).ok_or(NO_LIST)?;
                // Eva Native takes the context length and the levels from the same list.
                eva_turns::learn_facts(base, eva_turns::read_facts(&body));
                parse(&body).ok_or(NO_LIST)
            }
            Err(ureq::Error::Status(401 | 403, _)) => {
                Err("The service refused the saved key. Change it in Models.")
            }
            Err(ureq::Error::Status(..)) | Ok(_) => Err(NO_LIST),
            Err(ureq::Error::Transport(_)) if own => Err("This model server does not answer. Start it and refresh again."),
            Err(ureq::Error::Transport(_)) => Err("Eva could not reach this service. The last list is kept."),
        }
    }

    fn try_model(&self, rec: &SharedProviderRecord, key: &str) -> Result<(), String> {
        crate::model_connections::try_model(rec, key)
    }
}

/// Makers whose newest models are the first choice from OpenRouter's long list.
const WELL_KNOWN: [&str; 10] = [
    "anthropic", "openai", "google", "x-ai", "deepseek", "qwen", "z-ai", "moonshotai", "mistralai", "meta-llama",
];

pub(super) fn from_openrouter(mut models: Vec<openrouter_catalog::Model>) -> Vec<Listed> {
    // Newest first, so that the first choice and the list itself start with what people look for.
    models.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| a.id.cmp(&b.id)));
    let mut taken = std::collections::HashMap::new();
    models
        .into_iter()
        .map(|m| {
            let free = m.id.ends_with(":free");
            let maker = m.id.split('/').next().unwrap_or_default();
            let place = if free { "free" } else { maker };
            let mut suggested = m.id == "openrouter/auto";
            // `model:batch` and the like are the same model with other terms.
            if m.tools && !m.draws && (free || (!m.id.contains(':') && WELL_KNOWN.contains(&maker))) {
                let count = taken.entry(place.to_owned()).or_insert(0);
                *count += 1;
                suggested |= *count <= if free { 3 } else { 2 };
            }
            Listed {
                name: m.name,
                efforts: m.efforts.iter().map(|l| l.to_string()).collect(),
                default_effort: m.default_effort.into(),
                context: m.context,
                tools: Some(m.tools),
                images: Some(m.images),
                video: Some(m.video),
                input: m.input_per_million,
                output: m.output_per_million,
                suggested,
                id: m.id,
            }
        })
        .collect()
}

/// Models that do something other than answer in text. A chat with them would only fail.
fn answers_in_text(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    ![
        "embed", "whisper", "tts", "dall-e", "moderation", "gpt-image", "transcribe", "realtime", "sora", "rerank",
        "imagen", "veo-", "speech", "-ocr",
    ]
    .iter()
    .any(|word| id.contains(word))
}

fn read(reader: impl Read) -> Option<Value> {
    let mut bytes = Vec::new();
    reader.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_BYTES).then(|| serde_json::from_slice(&bytes).ok())?
}

/// The list of an OpenAI-compatible service. Some send the rows without the `data` around them.
pub(super) fn parse(body: &Value) -> Option<Vec<Listed>> {
    let rows = body["data"].as_array().or_else(|| body.as_array())?;
    let mut found: Vec<(i64, Listed)> = Vec::new();
    for row in rows {
        let Some(raw) = row["id"].as_str() else { continue };
        let id = raw.strip_prefix("models/").unwrap_or(raw);
        if !valid_model(id) || !answers_in_text(id) || found.iter().any(|(_, m)| m.id == id) {
            continue;
        }
        let number = |keys: &[&str]| keys.iter().find_map(|k| row[*k].as_u64()).filter(|n| *n > 0);
        let name = row["display_name"].as_str().or_else(|| row["name"].as_str()).unwrap_or_default();
        let clean = name != raw && (1..=80).contains(&name.chars().count()) && !name.chars().any(char::is_control);
        found.push((
            row["created"].as_i64().unwrap_or_default(),
            Listed {
                id: id.into(),
                name: if clean { name.into() } else { String::new() },
                context: number(&["context_length", "context_window", "max_context_length", "max_model_len", "max_input_tokens"]),
                tools: row["capabilities"]["function_calling"].as_bool(),
                images: row["capabilities"]["vision"].as_bool(),
                ..Default::default()
            },
        ));
        if found.len() == MAX_MODELS {
            break;
        }
    }
    found.sort_by_key(|(created, _)| std::cmp::Reverse(*created));
    let mut models: Vec<_> = found.into_iter().map(|(_, m)| m).collect();
    suggest_first(&mut models, 8);
    (!models.is_empty()).then_some(models)
}

/// Without anything better to go by, the first few of a long list are its first choice.
pub(super) fn suggest_first(models: &mut [Listed], count: usize) {
    if models.len() > LONG {
        models.iter_mut().take(count).for_each(|m| m.suggested = true);
    }
}

/// What Eva Native learned about the models of a service, by model ID. It keeps this in a file of the
/// data folder. The empty ID stands for the model that the service takes by itself. Without the file,
/// or when it cannot be read, nothing is known.
pub(super) fn learned(dir: &Path, service: &str) -> BTreeMap<String, Listed> {
    let file = std::fs::read(dir.join("model-facts.json")).unwrap_or_default();
    let mut all: Value = serde_json::from_slice(&file).unwrap_or_default();
    let Value::Object(models) = all[service]["models"].take() else { return BTreeMap::new() };
    let fact = |(id, mut row): (String, Value)| {
        row.as_object_mut()?.insert("id".into(), "model".into());
        Some((id.clone(), Listed { id, tools: row["tools"].as_bool(), ..from_tool(&row)? }))
    };
    models.into_iter().filter(|(id, _)| id.is_empty() || valid_model(id)).filter_map(fact).collect()
}

/// A row of a vendor's own tool: `{id, label, efforts, default_effort}` and what else it says.
pub(super) fn from_tool(row: &Value) -> Option<Listed> {
    let id = row["id"].as_str().filter(|id| !id.is_empty() && id.len() <= 192)?;
    let efforts = row["efforts"].as_array().map_or(&[][..], Vec::as_slice);
    Some(Listed {
        id: id.into(),
        name: row["label"].as_str().filter(|l| *l != id).unwrap_or_default().into(),
        efforts: efforts.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        default_effort: row["default_effort"].as_str().unwrap_or_default().into(),
        context: row["context"].as_u64().filter(|n| *n > 0),
        // These programs work with tools by themselves.
        tools: Some(row["tools"].as_bool().unwrap_or(true)),
        images: row["images"].as_bool(),
        video: row["video"].as_bool(),
        ..Default::default()
    })
}

//! What the sign-in offers: its models, and the effort levels each one takes.

use std::time::{Duration, Instant};

use eva_harness::HarnessError;
use serde_json::{json, Value};

use crate::failure;
use crate::pool::Servers;
use crate::program::SignIn;
use crate::server::{lock, Server};

/// The list changes with releases, not from one message to the next.
const FRESH: Duration = Duration::from_secs(600);
const PAGES: usize = 20;

/// A model of the sign-in, with what Codex says about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
    pub label: String,
    /// The effort levels as Codex names them, in its order.
    pub efforts: Vec<String>,
    /// The level that the model uses when nobody chose one. Empty when Codex did not say.
    pub default_effort: String,
    pub images: bool,
    /// The model that Codex itself would use.
    pub is_default: bool,
}

impl ModelInfo {
    /// One row of Codex's `model/list`.
    pub fn read(row: &Value) -> Option<Self> {
        let id = row["model"].as_str().or(row["id"].as_str()).filter(|id| !id.is_empty())?;
        let efforts = row["supportedReasoningEfforts"].as_array().into_iter().flatten();
        Some(Self {
            id: id.into(),
            label: row["displayName"].as_str().filter(|name| !name.trim().is_empty()).unwrap_or(id).into(),
            efforts: efforts.filter_map(|e| Some(e["reasoningEffort"].as_str()?.to_string())).collect(),
            default_effort: row["defaultReasoningEffort"].as_str().unwrap_or_default().into(),
            images: row["inputModalities"].as_array().is_none_or(|kinds| kinds.iter().any(|kind| kind == "image")),
            is_default: row["isDefault"] == true,
        })
    }
}

/// Codex's answer about whose sign-in this is (`account/read`), for a caller that knows the account
/// by something else than its folder.
pub fn account(sign_in: &SignIn) -> Result<Value, HarnessError> {
    Servers::installed().account(sign_in)
}

impl Servers {
    /// As [`account`], for the app servers of these.
    pub fn account(&self, sign_in: &SignIn) -> Result<Value, HarnessError> {
        read(&*self.get(sign_in)?)
    }

    /// As [`models`], for the app servers of these.
    pub fn models(&self, sign_in: &SignIn) -> Result<Vec<ModelInfo>, HarnessError> {
        listed(&*self.get(sign_in)?)
    }
}

/// How much of the plan behind this sign-in is used, as Codex counts it now.
pub fn plan_limits(sign_in: &SignIn) -> Vec<failure::PlanLimit> {
    Servers::installed().get(sign_in).map(|server| failure::limits(&server)).unwrap_or_default()
}

/// Structured windows, per-model limits and credits behind this sign-in.
pub fn plan_report(sign_in: &SignIn) -> Option<failure::PlanReport> {
    Servers::installed().get(sign_in).ok().and_then(|server| failure::report(&server))
}

/// The models that this sign-in can use now.
pub fn models(sign_in: &SignIn) -> Result<Vec<ModelInfo>, HarnessError> {
    Servers::installed().models(sign_in)
}

pub(crate) fn listed(server: &Server) -> Result<Vec<ModelInfo>, HarnessError> {
    let mut known = lock(&server.models);
    if let Some((_, models)) = known.as_ref().filter(|(at, _)| at.elapsed() < FRESH) {
        return Ok(models.clone());
    }
    let mut models: Vec<ModelInfo> = Vec::new();
    let mut cursor = Value::Null;
    for _ in 0..PAGES {
        let ask = json!({"cursor": cursor, "limit": 50, "includeHidden": false});
        let page = server.call("model/list", ask).map_err(failure::of_request)?;
        let rows = page["data"].as_array().into_iter().flatten().filter(|row| row["hidden"] != true);
        models.extend(rows.filter_map(ModelInfo::read));
        cursor = page["nextCursor"].clone();
        if cursor.as_str().is_none_or(str::is_empty) {
            break;
        }
    }
    *known = Some((Instant::now(), models.clone()));
    Ok(models)
}

/// Codex can also run on an API key or without any sign-in. Eva offers it as the ChatGPT plan.
pub(crate) fn check(server: &Server) -> Result<(), HarnessError> {
    if read(server)?["account"]["type"] == "chatgpt" { Ok(()) } else { Err(failure::sign_in()) }
}

fn read(server: &Server) -> Result<Value, HarnessError> {
    server.call("account/read", json!({"refreshToken": false})).map_err(failure::of_request)
}

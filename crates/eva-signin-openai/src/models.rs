//! The models that an account can use now.

use serde::Serialize;
use serde_json::Value;

use crate::accounts::{status, Accounts};
use crate::Trouble;

/// A model of the plan. OpenAI's pages promise the first two fields only. The others are used when
/// the answer has them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PlanModel {
    pub id: String,
    pub label: String,
    pub context: Option<u64>,
    pub efforts: Option<Vec<String>>,
    pub default_effort: String,
    pub images: Option<bool>,
}

impl PlanModel {
    fn read(row: &Value) -> Option<Self> {
        let id = row["slug"].as_str().filter(|id| !id.is_empty())?;
        let names = |list: &Value, field: &str| -> Option<Vec<String>> {
            Some(list.as_array()?.iter().filter_map(|one| Some(one.as_str().or(one[field].as_str())?.to_string())).collect())
        };
        Some(Self {
            id: id.into(),
            label: row["display_name"].as_str().filter(|name| !name.trim().is_empty()).unwrap_or(id).into(),
            context: row["context_window"].as_u64().filter(|tokens| *tokens > 0),
            efforts: names(&row["supported_reasoning_levels"], "effort"),
            default_effort: row["default_reasoning_level"].as_str().unwrap_or_default().into(),
            images: names(&row["input_modalities"], "type").map(|kinds| kinds.iter().any(|kind| kind == "image")),
        })
    }
}

impl Accounts {
    /// In OpenAI's own order, and only the ones it wants shown.
    pub fn models(&self, id: &str) -> Result<Vec<PlanModel>, Trouble> {
        let address = format!("{}/models", self.place.api());
        let token = self.token(id, None)?;
        let mut said = self.wire.get(&address, Some(&token))?;
        if said.status == 401 {
            said = self.wire.get(&address, Some(&self.token(id, Some(&token))?))?;
        }
        let rows = said.body["models"].as_array().filter(|_| said.status == 200).ok_or_else(|| status(&said))?;
        Ok(rows.iter().filter(|row| row["visibility"] == "list").filter_map(PlanModel::read).collect())
    }
}

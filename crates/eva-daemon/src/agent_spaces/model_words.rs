//! "Use Gemini 4 Neon with extra high thinking": the words for a model and its level, turned into
//! the choice that a routine or an agent saves. Only models that are set up here can be named.
use crate::{config::EvaConfig, db::EvaDb, model_catalog};
use serde_json::Value;

#[derive(Clone, Debug)]
struct Choice {
    selector: String,
    label: String,
    /// Other names for it, such as its ID and the name the provider uses.
    names: Vec<String>,
    levels: Vec<String>,
}

/// The models that a routine can use on this computer.
#[derive(Clone, Debug, Default)]
pub(crate) struct Models(Vec<Choice>);

/// Words around a name that say nothing about which model is meant.
const FILLER: [&str; 13] =
    ["with", "at", "on", "the", "model", "level", "effort", "thinking", "reasoning", "mode", "and", "using", "in"];
const LEVELS: [&str; 8] = ["off", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"];

fn words(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// `extra high`, `x-high` and `very high` are one word for a level.
fn joined(words: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in words {
        let before = out.last().map(String::as_str);
        if word == "high" && matches!(before, Some("extra" | "x" | "very")) {
            out.pop();
            out.push("xhigh".into());
        } else if word == "maximum" {
            out.push("max".into());
        } else {
            out.push(word);
        }
    }
    out
}

fn model_of(lane: &eva_router::Lane) -> &str {
    use eva_router::LaneKind::{ChatGpt, Cli, Codex, OpenAi, Vertex};
    match &lane.kind {
        Vertex { model, .. } | OpenAi { model, .. } | Codex { model, .. } | ChatGpt { model, .. } => model,
        Cli { .. } => "",
    }
}

impl Models {
    pub(crate) fn here(cfg: &EvaConfig, db: &EvaDb) -> Self {
        let lanes = crate::local::native_lanes_for_chat(cfg, db, None).unwrap_or_default();
        let usable = lanes.iter().filter(|l| l.enabled && !l.id.contains(':') && !matches!(l.kind, eva_router::LaneKind::Cli { .. }));
        Self(
            usable
                .map(|l| Choice {
                    selector: format!("lane:{}", l.id),
                    label: l.display_label(&l.id).to_string(),
                    names: vec![l.id.clone(), model_of(l).to_string()],
                    levels: model_catalog::lane_thinking_levels(l),
                })
                .collect(),
        )
    }

    pub(super) fn labels(&self) -> String {
        self.0.iter().map(|c| c.label.as_str()).collect::<Vec<_>>().join(", ")
    }

    /// The one model that these words name.
    fn named(&self, asked: &[String]) -> Result<Option<&Choice>, String> {
        if asked.is_empty() {
            return Ok(None);
        }
        let whole = asked.concat();
        let names = |c: &Choice| std::iter::once(&c.label).chain(&c.names).map(|n| words(n)).filter(|n| !n.is_empty()).collect::<Vec<_>>();
        if let Some(choice) = self.0.iter().find(|c| names(c).iter().any(|n| n.concat() == whole)) {
            return Ok(Some(choice));
        }
        let part = |c: &&Choice| names(c).iter().any(|n| asked.iter().all(|w| n.contains(w)) || n.concat().contains(&whole));
        let found: Vec<&Choice> = self.0.iter().filter(part).collect();
        match found[..] {
            [] => Ok(None),
            [one] => Ok(Some(one)),
            _ => {
                let names: Vec<&str> = found.iter().map(|c| c.label.as_str()).collect();
                Err(format!("'{}' can mean {}. Use one of these names.", asked.join(" "), names.join(" or ")))
            }
        }
    }

    /// The saved form of a model named in words, with its level when one is named.
    pub(crate) fn resolve(&self, said: &str) -> Result<String, String> {
        // What Eva wrote itself, for example when a card is sent back.
        for choice in &self.0 {
            if let Some(rest) = said.trim().strip_prefix(choice.selector.as_str()) {
                match rest.strip_prefix(':') {
                    Some(level) if choice.levels.iter().any(|l| l == level) => return Ok(said.trim().to_owned()),
                    None if rest.is_empty() => return Ok(choice.selector.clone()),
                    _ => (),
                }
            }
        }
        let asked: Vec<String> = joined(words(said)).into_iter().filter(|w| !FILLER.contains(&w.as_str())).collect();
        // The whole text first, since a level can be a part of a name.
        if let Some(choice) = self.named(&asked).ok().flatten() {
            return Ok(choice.selector.clone());
        }
        let level = asked.last().filter(|w| LEVELS.contains(&w.as_str())).cloned();
        let name = &asked[..asked.len() - usize::from(level.is_some())];
        if name.is_empty() && level.is_some() {
            return Err("Name the model together with its level, such as the first name in this list: ".to_owned() + &self.labels());
        }
        let Some(choice) = self.named(name)? else {
            return Err(format!(
                "There is no model named '{}' on this computer. Leave model out unless the person named one. The models here are: {}. Others are added in Models.",
                said.trim(),
                self.labels()
            ));
        };
        match level {
            None => Ok(choice.selector.clone()),
            Some(level) if choice.levels.contains(&level) => Ok(format!("{}:{level}", choice.selector)),
            Some(level) if choice.levels.is_empty() => {
                Err(format!("{} has no levels to choose, so '{level}' does not work. Leave the level out.", choice.label))
            }
            Some(level) => Err(format!("{} has no level '{level}'. It takes: {}.", choice.label, choice.levels.join(", "))),
        }
    }

    /// Replace every model named in these arguments. A model that is left open stays open.
    pub(crate) fn name_in(&self, args: &mut Value) -> Result<(), String> {
        match args {
            Value::Object(map) => {
                if let Some(model) = map.remove("use_model") {
                    map.entry("model").or_insert(model);
                }
                let level = ["level", "effort", "thinking"].iter().find_map(|k| map.remove(*k));
                let level = level.as_ref().and_then(Value::as_str).unwrap_or_default().trim().to_owned();
                let said = map.get("model").and_then(Value::as_str).unwrap_or_default().trim().to_owned();
                let open = |s: &str| matches!(s.to_lowercase().as_str(), "" | "none" | "current" | "same" | "auto");
                match (open(&said), open(&level)) {
                    (true, _) => {
                        map.remove("model");
                    }
                    // Back to the model that answers everywhere else.
                    _ if matches!(said.to_lowercase().as_str(), "default" | "usual" | "default model" | "the usual one") => {
                        map.insert("model".into(), "default".into());
                    }
                    (false, no_level) => {
                        let all = if no_level { said } else { format!("{said} {level}") };
                        map.insert("model".into(), self.resolve(&all).map_err(|why| format!("model: {why}"))?.into());
                    }
                }
                map.values_mut().try_for_each(|v| self.name_in(v))
            }
            Value::Array(items) => items.iter_mut().try_for_each(|v| self.name_in(v)),
            _ => Ok(()),
        }
    }

    #[cfg(test)]
    pub(crate) fn of(all: &[(&str, &str, &[&str])]) -> Self {
        let owned = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        let choice = |(id, label, levels): &(&str, &str, &[&str])| Choice {
            selector: format!("lane:{id}"),
            label: label.to_string(),
            names: vec![id.to_string()],
            levels: owned(levels),
        };
        Self(all.iter().map(choice).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_model_is_found_by_the_words_people_use_for_it() {
        let models = Models::of(&[
            ("vertex", "Gemini 4 Neon", &["low", "medium", "high", "xhigh"]),
            ("local", "Local model", &[]),
            ("big", "Qwen 4 Max", &["low", "high"]),
            ("old", "Gemini 3 Neon", &["high"]),
        ]);
        for (said, want) in [
            ("gemini 4 neon xhigh", "lane:vertex:xhigh"),
            ("Gemini 4 Neon", "lane:vertex"),
            ("gemini-4-neon with extra high thinking", "lane:vertex:xhigh"),
            ("Gemini4 Neon (X-High)", "lane:vertex:xhigh"),
            ("the local model", "lane:local"),
            ("qwen 4 max", "lane:big"),
            ("qwen 4 max high", "lane:big:high"),
            ("qwen", "lane:big"),
            ("lane:vertex:high", "lane:vertex:high"),
        ] {
            assert_eq!(models.resolve(said).as_deref(), Ok(want), "{said}");
        }
        assert!(models.resolve("neon").unwrap_err().contains("Gemini 4 Neon or Gemini 3 Neon"));
        assert!(models.resolve("gemini 3 neon max").unwrap_err().contains("It takes: high"));
        assert!(models.resolve("local high").unwrap_err().contains("no levels"));
        assert!(models.resolve("gpt 9").unwrap_err().contains("Leave model out unless"));
        assert!(models.resolve("high").unwrap_err().contains("together with its level"));

        let mut args = json!({"team":[{"name":"A","model":"qwen","level":"high"},{"name":"B","use_model":"default"},{"name":"C","model":null}]});
        models.name_in(&mut args).unwrap();
        assert_eq!(args, json!({"team":[{"name":"A","model":"lane:big:high"},{"name":"B","model":"default"},{"name":"C"}]}));
    }
}

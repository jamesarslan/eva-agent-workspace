//! Questions with fields. The agent sends the names, the kinds and the choices of each one.
use serde_json::{json, Map, Value};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Field {
    pub name: String,
    pub label: String,
    /// Optional short header shown above the question.
    pub header: Option<String>,
    /// `text`, `number`, `radio` or `checkbox`.
    pub kind: &'static str,
    /// The value that the agent wants, and what a person reads.
    pub options: Vec<(String, String)>,
    /// Optional description for each choice, aligned by index with `options`.
    pub option_descriptions: Vec<Option<String>>,
    /// Whether the person may also write an own answer beside the listed choices.
    pub allow_other: bool,
    pub value: Option<Value>,
    pub required: bool,
    whole: bool,
    yes_no: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form {
    pub key: String,
    pub message: String,
    pub fields: Vec<Field>,
}

const YES: &str = "yes";

impl Form {
    pub(crate) fn read(key: &str, params: &Value) -> Option<Self> {
        if params["mode"] != "form" { return None; }
        let asked = &params["requestedSchema"];
        let must: Vec<&str> = asked["required"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let fields = asked["properties"].as_object()?.iter().map(|(name, about)| Field::read(name, about, must.contains(&name.as_str()))).collect::<Option<Vec<_>>>()?;
        (!fields.is_empty()).then(|| Self { key: key.into(), message: params["message"].as_str().unwrap_or_default().into(), fields })
    }

    /// What the person gave, in the kinds that the agent asked for.
    pub fn answers(&self, given: &Map<String, Value>) -> Map<String, Value> {
        self.fields.iter().filter_map(|field| Some((field.name.clone(), field.answer(given.get(&field.name)?)?))).collect()
    }
}

impl Field {
    fn read(name: &str, about: &Value, required: bool) -> Option<Self> {
        let text = |value: &Value| value.as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_string);
        let mut label = text(&about["title"]).unwrap_or_else(|| name.replace('_', " "));
        if let Some(more) = text(&about["description"]) { label = format!("{label}: {more}"); }
        let kind = about["type"].as_str()?;
        let many = &about["items"];
        let of = |place: &Value| -> Vec<(String, String)> {
            let titled = place["oneOf"].as_array().or_else(|| place["anyOf"].as_array()).into_iter().flatten()
                .filter_map(|one| Some((one["const"].as_str()?.to_string(), one["title"].as_str().or(one["const"].as_str())?.to_string())));
            let plain = place["enum"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|one| (one.to_string(), one.to_string()));
            titled.chain(plain).collect()
        };
        let mut field = Self { name: name.into(), label, required, value: about.get("default").filter(|value| !value.is_null()).cloned(), ..Self::default() };
        match kind {
            "string" => { field.options = of(about); field.kind = if field.options.is_empty() { "text" } else { "radio" }; }
            "number" | "integer" => { field.kind = "number"; field.whole = kind == "integer"; }
            "boolean" => {
                field.kind = "radio";
                field.yes_no = true;
                field.options = vec![(YES.into(), "Yes".into()), ("no".into(), "No".into())];
                field.value = field.value.map(|value| json!(if value == true { YES } else { "no" }));
            }
            "array" => { field.kind = "checkbox"; field.options = of(many); }
            _ => return None,
        }
        // A choice without choices cannot be answered.
        (kind != "array" || !field.options.is_empty()).then_some(field)
    }

    fn answer(&self, given: &Value) -> Option<Value> {
        let text = given.as_str().map(str::trim);
        match self.kind {
            _ if self.yes_no => Some(json!(given == &Value::Bool(true) || text.is_some_and(|text| text.eq_ignore_ascii_case(YES)))),
            "number" => {
                let number = given.as_f64().or_else(|| text?.parse().ok())?;
                if self.whole { Some(json!(number.round() as i64)) } else { serde_json::Number::from_f64(number).map(Value::Number) }
            }
            "checkbox" => Some(Value::Array(match given {
                Value::Array(all) => all
                    .iter()
                    .filter_map(|one| {
                        let s = one.as_str()?.trim();
                        if s.is_empty() {
                            return None;
                        }
                        self.option(s).or_else(|| self.allow_other.then(|| s.to_string()))
                    })
                    .map(Value::String)
                    .collect(),
                _ => {
                    let s = text?.trim();
                    if s.is_empty() {
                        Vec::new()
                    } else {
                        self.option(s)
                            .or_else(|| self.allow_other.then(|| s.to_string()))
                            .map(Value::String)
                            .into_iter()
                            .collect()
                    }
                }
            })),
            "radio" => {
                let s = text?.trim();
                if s.is_empty() {
                    None
                } else {
                    self.option(s)
                        .or_else(|| self.allow_other.then(|| s.to_string()))
                        .map(Value::String)
                }
            }
            _ => text.filter(|text| !text.is_empty()).map(|text| json!(text)),
        }
    }

    /// A choice by its value or by the words that the person saw.
    fn option(&self, given: &str) -> Option<String> {
        let by = |given: &str| self.options.iter().find(|(value, label)| value == given || label.eq_ignore_ascii_case(given));
        by(given).map(|(value, _)| value.clone())
    }
}

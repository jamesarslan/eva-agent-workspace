//! Only an explicit owner action fetches the provider's public model list.
//! Search runs in the browser. The URL, headers and body never come from the form.
use super::{err, owner, shared, LocalState};
use axum::extract::{rejection::JsonRejection, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use std::time::Duration;
use tokio::sync::Semaphore;

const URL: &str = "https://openrouter.ai/api/v1/models";
const MAX_BYTES: u64 = 4 * 1024 * 1024;
static SLOT: Semaphore = Semaphore::const_new(1);

#[derive(Serialize, Debug)]
pub(super) struct Model {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) context: Option<u64>,
    pub(super) tools: bool,
    pub(super) images: bool,
    pub(super) video: bool,
    /// It also draws. People look for such a model by its name, not for a chat.
    #[serde(skip)]
    pub(super) draws: bool,
    pub(super) reasoning: bool,
    /// The levels this model takes, weakest first. A model that thinks without saying how gets
    /// every level, because OpenRouter then picks the nearest one.
    pub(super) efforts: Vec<&'static str>,
    pub(super) default_effort: &'static str,
    pub(super) input_per_million: Option<f64>,
    pub(super) output_per_million: Option<f64>,
    pub(super) created: i64,
}

fn efforts(row: &Value, reasoning: bool) -> (Vec<&'static str>, &'static str) {
    let level = |wanted: &Value| eva_router::EFFORT_LEVELS.into_iter().find(|l| wanted == l);
    let Some(said) = row["reasoning"]["supported_efforts"].as_array() else {
        return (if reasoning { eva_router::EFFORT_LEVELS.to_vec() } else { Vec::new() }, "");
    };
    let levels = eva_router::EFFORT_LEVELS.into_iter().filter(|l| said.iter().any(|s| s == l)).collect();
    (levels, level(&row["reasoning"]["default_effort"]).unwrap_or_default())
}

/// The name without the maker in front of it, which the model ID already says.
fn name(row: &Value) -> String {
    let said = row["name"].as_str().unwrap_or_default().trim();
    let short = said.split_once(": ").map_or(said, |(_, rest)| rest).trim();
    if short.is_empty() || short.chars().count() > 80 || short.chars().any(char::is_control) {
        return String::new();
    }
    short.to_owned()
}

fn per_million(v: &Value) -> Option<f64> {
    let n = v.as_str()?.parse::<f64>().ok()? * 1_000_000.;
    (n.is_finite() && n >= 0.).then_some(n)
}

pub(super) fn parse(reader: impl Read) -> Option<Vec<Model>> {
    let mut bytes = Vec::new();
    reader.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let body: Value = serde_json::from_slice(&bytes).ok()?;
    eva_turns::learn_facts(crate::model_connections::ENDPOINT, eva_turns::read_facts(&body));
    let mut rows = BTreeMap::new();
    for row in body.get("data")?.as_array()? {
        let Some(id) = row["id"].as_str().filter(|id| shared::valid_model(id)) else {
            continue;
        };
        let has = |v: &Value, flag: &str| v.as_array().is_some_and(|p| p.iter().any(|i| i == flag));
        if !has(&row["architecture"]["output_modalities"], "text") {
            continue;
        }
        let params = &row["supported_parameters"];
        let reasoning = has(params, "reasoning_effort") || has(params, "reasoning");
        let (efforts, default_effort) = efforts(row, reasoning);
        rows.entry(id).or_insert_with(|| Model {
            id: id.into(),
            name: name(row),
            context: row["context_length"].as_u64().filter(|n| *n > 0),
            tools: has(params, "tools"),
            images: has(&row["architecture"]["input_modalities"], "image"),
            video: has(&row["architecture"]["input_modalities"], "video"),
            draws: has(&row["architecture"]["output_modalities"], "image"),
            reasoning,
            efforts,
            default_effort,
            input_per_million: per_million(&row["pricing"]["prompt"]),
            output_per_million: per_million(&row["pricing"]["completion"]),
            created: row["created"].as_i64().unwrap_or_default(),
        });
        if rows.len() == 2048 {
            break;
        }
    }
    (!rows.is_empty()).then(|| rows.into_values().collect())
}

pub(super) fn fetch() -> Option<Vec<Model>> {
    let response = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(8))
        .build()
        .get(URL)
        .set("Accept", "application/json")
        .call()
        .ok()?;
    if response.status() != 200 {
        return None;
    }
    parse(response.into_reader())
}

pub(super) async fn run(
    State(state): State<LocalState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
    body: Result<Json<Value>, JsonRejection>,
) -> Response {
    if let Err(e) = owner(&state.cfg, &headers) {
        return e;
    }
    if query.is_some() || !matches!(body, Ok(Json(Value::Object(fields))) if fields.is_empty()) {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Send an empty JSON object.",
        );
    }
    let Ok(slot) = SLOT.try_acquire() else {
        return err(
            StatusCode::CONFLICT,
            "busy",
            "Already checking the model list.",
        );
    };
    match tokio::task::spawn_blocking(move || {
        let _slot = slot;
        fetch()
    })
    .await
    {
        Ok(Some(models)) => Json(serde_json::json!({ "models": models })).into_response(),
        _ => err(
            StatusCode::BAD_GATEWAY,
            "unavailable",
            "Could not load models. Enter a model ID or page link.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn public_models_only_return_valid_text_ids_and_selected_metadata() {
        let model = |id: &str| json!({"id": id, "description": "omitted", "architecture":{"output_modalities":["text"]}});
        let mut coder = model("studio/coder");
        coder["supported_parameters"] = json!(["tools", "reasoning_effort"]);
        coder["context_length"] = json!(65536);
        coder["pricing"] = json!({"prompt": "0.000001", "completion":"0"});
        coder["name"] = json!("Studio: Coder");
        coder["architecture"]["input_modalities"] = json!(["text", "image"]);
        coder["reasoning"] = json!({"supported_efforts":["high", "low", "minimal"], "default_effort":"high"});
        let mut alias = model("studio/auto");
        alias["pricing"] = json!({"prompt":"-1", "completion":"inf"});
        let input = json!({"data":[coder,alias,model("studio/coder"),model("wrong id"),model("https://example.com"),
            {"id":"studio/image","architecture":{"output_modalities":["image"]}}, null]});
        let rows = parse(input.to_string().as_bytes()).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "studio/auto");
        assert!(rows[0].input_per_million.is_none() && rows[0].output_per_million.is_none());
        assert!(!rows[0].tools && !rows[0].reasoning);
        assert_eq!(rows[1].context, Some(65536));
        assert!(rows[1].tools && rows[1].reasoning && rows[1].images);
        assert_eq!((rows[1].name.as_str(), rows[1].efforts.as_slice(), rows[1].default_effort), ("Coder", &["low", "high"][..], "high"));
        assert!(rows[0].efforts.is_empty() && !rows[0].images);
        assert_eq!(rows[1].input_per_million, Some(1.));
        assert_eq!(rows[1].output_per_million, Some(0.));
        assert!(!serde_json::to_string(&rows).unwrap().contains("omitted"));
    }

    #[test]
    fn public_models_reject_oversized_empty_or_malformed_lists() {
        let mut oversized =
            br#"{"data":[{"id":"studio/model","architecture":{"output_modalities":["text"]}}]}"#
                .to_vec();
        oversized.resize(MAX_BYTES as usize + 1, b' ');
        assert!(parse(oversized.as_slice()).is_none());
        for body in ["", "{}", "[]", r#"{"data":[]}"#, r#"{"data":[{}]}"#] {
            assert!(parse(body.as_bytes()).is_none());
        }
    }

    #[tokio::test]
    async fn public_models_require_owner_and_accept_no_url_query_or_key() {
        let mut cfg = crate::config::EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let home = tempfile::tempdir().unwrap();
        let (db, _) = crate::db::EvaDb::open_daemon(home.path()).unwrap();
        let app: axum::Router = super::super::routes_with_db(std::sync::Arc::new(cfg), db);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/api/local/model-router/openrouter/models",
            listener.local_addr().unwrap()
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let result = tokio::task::spawn_blocking(move || {
            let post = |suffix: &str, body: &str, owner: bool| {
                let mut req =
                    ureq::post(&format!("{url}{suffix}")).set("Content-Type", "application/json");
                if owner {
                    req = req.set("cf-access-authenticated-user-email", "owner@example.com");
                }
                match req.send_string(body) {
                    Ok(r) | Err(ureq::Error::Status(_, r)) => r.status(),
                    Err(e) => panic!("{e}"),
                }
            };
            let _slot = SLOT.try_acquire().unwrap();
            assert_eq!(post("", "{}", false), 403);
            for (query, body) in [
                ("", r#"{"api_key":"example"}"#),
                ("?url=example", "{}"),
                ("", "[]"),
                ("", "{"),
            ] {
                assert_eq!(post(query, body, true), 400);
            }
            assert_eq!(post("", "{}", true), 409);
        })
        .await;
        server.abort();
        result.unwrap();
    }
}

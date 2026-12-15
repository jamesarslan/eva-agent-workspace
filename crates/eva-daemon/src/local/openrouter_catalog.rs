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
struct Model {
    id: String,
    context: Option<u64>,
    tools: bool,
    reasoning: bool,
    input_per_million: Option<f64>,
    output_per_million: Option<f64>,
}

fn per_million(v: &Value) -> Option<f64> {
    let n = v.as_str()?.parse::<f64>().ok()? * 1_000_000.;
    (n.is_finite() && n >= 0.).then_some(n)
}

fn parse(reader: impl Read) -> Option<Vec<Model>> {
    let mut bytes = Vec::new();
    reader.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let body: Value = serde_json::from_slice(&bytes).ok()?;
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
        rows.entry(id).or_insert_with(|| Model {
            id: id.into(),
            context: row["context_length"].as_u64().filter(|n| *n > 0),
            tools: has(params, "tools"),
            reasoning: has(params, "reasoning_effort") || has(params, "reasoning"),
            input_per_million: per_million(&row["pricing"]["prompt"]),
            output_per_million: per_million(&row["pricing"]["completion"]),
        });
        if rows.len() == 2048 {
            break;
        }
    }
    (!rows.is_empty()).then(|| rows.into_values().collect())
}

fn fetch() -> Option<Vec<Model>> {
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
        assert!(rows[1].tools && rows[1].reasoning);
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

//! Web reading and web search for every agent, and the owner's setting for search
//! (`GET` / `PUT /api/settings/web-search`, `POST /api/settings/web-search/try`).
//!
//! The choice lives in one small file of the data folder that the command line reads too, so
//! "off" is off in Chat, routines, Work, `eva run` and the MCP tools alike. It is read again for
//! every message.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use eva_harness::Tool;
use eva_webtools::{SearchChain, SearchChoice, SearchUse, SourceId, WebConfig};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::config::EvaConfig;
use crate::db::EvaDb;
use crate::work_sessions_api::check_owner;

fn web_config(cfg: &EvaConfig, dir: &Path) -> WebConfig {
    cfg.web.to_webtools_config().with_owner_browser(dir, eva_router::own_key).with_search(SearchChoice::load(dir))
}

/// `read_page` and, unless the owner switched it off, `search_web`.
pub(crate) fn tools(cfg: &EvaConfig, db: &EvaDb) -> Vec<Box<dyn Tool>> {
    if !cfg.web.enabled {
        return Vec::new();
    }
    eva_webtools::build_tools(web_config(cfg, &db.data_dir()))
}

/// Keep the computer's search restrictions, but never contact configured
/// readers or private hosts from a free-search routine. Clear the reader
/// before conversion so we don't even load its credentials.
fn free_config(cfg: &EvaConfig, db: &EvaDb) -> Option<WebConfig> {
    let mut choice = SearchChoice::load(&db.data_dir());
    if !cfg.web.enabled || matches!(choice.sources, SearchUse::Off | SearchUse::Own) {
        return None;
    }
    choice.searxng_url.clear();
    let mut web = cfg.web.clone();
    web.reader_url.clear();
    web.allow_hosts.clear();
    Some(web.to_webtools_config().with_search(choice))
}

pub(crate) fn free_search_available(cfg: &EvaConfig, db: &EvaDb) -> bool {
    free_config(cfg, db).is_some()
}

pub(crate) fn free_tools(cfg: &EvaConfig, db: &EvaDb, seen: eva_webtools::PageObserver) -> Result<Vec<Box<dyn Tool>>, String> {
    let config = free_config(cfg, db)
        .ok_or("Web search settings on this computer do not allow free public sources.")?;
    Ok(eva_webtools::build_tools_watched(config, seen))
}

/// What `read_page` reads with, but always the page as it is now. None when it is switched off.
pub(crate) fn reader(cfg: &EvaConfig, dir: &Path) -> Option<Arc<dyn eva_webtools::WebBackend>> {
    cfg.web.enabled.then(|| eva_webtools::fresh_reader(&web_config(cfg, dir)))
}

/// The same tools, and `seen` hears which pages they found and opened.
pub(crate) fn watched_tools(cfg: &EvaConfig, db: &EvaDb, seen: eva_webtools::PageObserver) -> Vec<Box<dyn Tool>> {
    if !cfg.web.enabled {
        return Vec::new();
    }
    eva_webtools::build_tools_watched(web_config(cfg, &db.data_dir()), seen)
}

#[derive(Clone)]
struct Search {
    cfg: Arc<EvaConfig>,
    db: EvaDb,
}

pub(crate) fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    Router::new()
        .route("/api/settings/web-search", get(show).put(save))
        .route("/api/settings/web-search/try", post(try_it))
        .with_state(Search { cfg, db })
}

fn setting(st: &Search) -> Value {
    let dir = st.db.data_dir();
    let read = SearchChoice::read_with_resume(&dir);
    let problem = read.as_ref().err().cloned();
    let (choice, resume) = read.unwrap_or_else(|_| (SearchChoice::off(), None));
    let config = web_config(&st.cfg, &dir);
    let order = SearchChain::from_config(&config).map(|c| c.sources()).unwrap_or_default();
    let known = |id: SourceId| match id {
        SourceId::Searxng => !choice.searxng_url.is_empty(),
        SourceId::Firecrawl => config.firecrawl.is_some(),
        _ => true,
    };
    let source = |id: SourceId| json!({"id":id.as_str(),"title":id.title(),"own":id.is_own(),"ready":known(id)});
    json!({
        "enabled": st.cfg.web.enabled,
        "kitesurf": st.cfg.web.enabled && config.kitesurf.is_some(),
        "sources": choice.sources.as_str(),
        "resume_sources": resume.map(SearchUse::as_str),
        "searxng_url": choice.searxng_url,
        "order": order.iter().map(|id| id.title()).collect::<Vec<_>>(),
        "known": SourceId::ALL.into_iter().map(source).collect::<Vec<_>>(),
        "problem": problem,
    })
}

fn refuse(status: StatusCode, message: String) -> Response {
    (status, Json(json!({"error":message}))).into_response()
}

async fn off_thread(work: impl FnOnce() -> Response + Send + 'static) -> Response {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|_| {
        refuse(StatusCode::INTERNAL_SERVER_ERROR, "Eva could not finish this. Try again.".into())
    })
}

async fn show(State(st): State<Search>, headers: HeaderMap) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    off_thread(move || Json(setting(&st)).into_response()).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    sources: String,
    #[serde(default)]
    searxng_url: String,
    #[serde(default)]
    expected: Option<Expected>,
}

/// What the owner saw when opening Tools or Settings. Older API clients send only the new choice.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    sources: String,
    searxng_url: String,
    resume_sources: Option<String>,
}

async fn save(State(st): State<Search>, headers: HeaderMap, body: Bytes) -> Response {
    let who = match check_owner(&st.cfg, &headers) {
        Ok(who) => who,
        Err(r) => return r,
    };
    let Ok(change) = serde_json::from_slice::<Change>(&body) else {
        return refuse(StatusCode::BAD_REQUEST, "Send the search choice as sources and searxng_url.".into());
    };
    off_thread(move || {
        // A second tab may have changed the address or limited search to private sources.
        static SAVE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = SAVE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(expected) = &change.expected {
            let current = setting(&st);
            if current["sources"] != expected.sources || current["searxng_url"] != expected.searxng_url
                || current["resume_sources"].as_str() != expected.resume_sources.as_deref()
            {
                return refuse(StatusCode::CONFLICT, "Search settings changed elsewhere. Reload before trying again.".into());
            }
        }
        let choice = SearchUse::parse(&change.sources).and_then(|sources| SearchChoice::new(sources, &change.searxng_url));
        let choice = match choice {
            Ok(choice) => choice,
            Err(why) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, why),
        };
        if let Err(why) = choice.save(&st.db.data_dir()) {
            return refuse(StatusCode::INTERNAL_SERVER_ERROR, why);
        }
        st.db.append_audit(&who, "web_search_changed", choice.sources.as_str());
        Json(setting(&st)).into_response()
    })
    .await
}

/// One real search with the saved setting, so the owner sees who answers.
async fn try_it(State(st): State<Search>, headers: HeaderMap) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    off_thread(move || {
        let chain = st.cfg.web.enabled.then(|| SearchChain::from_config(&web_config(&st.cfg, &st.db.data_dir()))).flatten();
        let Some(chain) = chain else {
            return refuse(StatusCode::CONFLICT, eva_webtools::SEARCH_OFF.into());
        };
        let started = Instant::now();
        match chain.search("weather forecast", 3, false, &|| false) {
            Ok(answer) => Json(json!({
                "source": answer.source.map(SourceId::title),
                "results": answer.results.len(),
                "missed": answer.missed.iter().map(|(id, why)| format!("{} {why}", id.title())).collect::<Vec<_>>(),
                "millis": started.elapsed().as_millis() as u64,
            }))
            .into_response(),
            Err(why) => refuse(StatusCode::BAD_GATEWAY, why.to_string()),
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    async fn answer(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        (status, serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap()).unwrap())
    }

    #[test]
    fn free_search_excludes_configured_services_and_honors_the_owners_limits() {
        let db = EvaDb::for_test();
        let mut cfg = EvaConfig::default();
        cfg.web.reader_url = "https://reader.example.com".into();
        cfg.web.allow_hosts = vec!["local.example.com".into()];
        let dir = db.data_dir();
        let choose = |mode| SearchChoice::new(mode, "https://search.example.com").unwrap().save(&dir).unwrap();
        for first in [SearchUse::Auto, SearchUse::First(SourceId::Firecrawl), SearchUse::First(SourceId::Searxng)] {
            choose(first);
            let config = free_config(&cfg, &db).unwrap();
            assert!(config.firecrawl.is_none());
            assert!(config.allowed_hosts.is_empty());
            assert_eq!(SearchChain::from_config(&config).unwrap().sources(), [
                SourceId::DuckDuckGo, SourceId::Parallel, SourceId::Keenable, SourceId::Exa,
            ]);
            assert!(web_config(&cfg, &dir).firecrawl.is_some());
            assert_eq!(SearchChoice::load(&dir).sources, first);
        }
        choose(SearchUse::First(SourceId::Exa));
        assert_eq!(SearchChain::from_config(&free_config(&cfg, &db).unwrap()).unwrap().sources()[0], SourceId::Exa);
        for mode in [SearchUse::Off, SearchUse::Own] {
            choose(mode);
            assert!(!free_search_available(&cfg, &db));
            assert!(free_tools(&cfg, &db, Arc::new(|_| {})).is_err());
        }
        choose(SearchUse::Auto);
        cfg.web.enabled = false;
        assert!(free_tools(&cfg, &db, Arc::new(|_| {})).is_err());
    }

    #[tokio::test]
    async fn off_remembers_own_sources_and_a_stale_search_switch_cannot_overwrite_them() {
        let st = Search { cfg: Arc::new(EvaConfig::default()), db: EvaDb::for_test() };
        let put = |body: Value| {
            let st = st.clone();
            async move { answer(save(State(st), HeaderMap::new(), Bytes::from(body.to_string())).await).await }
        };
        let url = "http://127.0.0.1:8080";
        let (_, initial) = put(json!({"sources":"own","searxng_url":url})).await;
        assert_eq!(initial["sources"], "own");
        let (_, off) = put(json!({"sources":"off","searxng_url":url,
            "expected":{"sources":"own","searxng_url":url}})).await;
        assert_eq!(off["resume_sources"], "own");
        let edited = "http://127.0.0.1:8081";
        let (_, changed) = put(json!({"sources":"off","searxng_url":edited})).await;
        assert_eq!(changed["resume_sources"], "own");
        let old = json!({"sources":"off","searxng_url":url,"resume_sources":"own"});
        let (status, _) = put(json!({"sources":"own","searxng_url":url,"expected":old})).await;
        assert_eq!(status, StatusCode::CONFLICT);
        let reopened = setting(&st);
        assert_eq!((reopened["sources"].as_str(), reopened["searxng_url"].as_str()), (Some("off"), Some(edited)));
        let (_, restored) = put(json!({"sources":reopened["resume_sources"],"searxng_url":edited,
            "expected":{"sources":"off","searxng_url":edited,"resume_sources":"own"}})).await;
        assert_eq!(restored["sources"], "own");
        assert_eq!(restored["order"], json!(["SearXNG"]));
        assert!(restored["resume_sources"].is_null());
        std::fs::write(st.db.data_dir().join("web-search.json"), r#"{"sources":"off"}"#).unwrap();
        let legacy = setting(&st);
        assert_eq!(legacy["sources"], "off");
        assert!(legacy["resume_sources"].is_null());
    }

    #[tokio::test]
    async fn search_works_without_setup_and_off_takes_the_tool_away() {
        let db = EvaDb::open(std::env::temp_dir().join(format!("eva-web-search-{}", uuid::Uuid::new_v4().simple())).join("eva.db")).unwrap();
        let cfg = Arc::new(EvaConfig::default());
        let st = Search { cfg: Arc::clone(&cfg), db: db.clone() };
        let get = || async { answer(show(State(st.clone()), HeaderMap::new()).await).await };
        let put = |body: &'static str| {
            let st = st.clone();
            async move { answer(save(State(st), HeaderMap::new(), Bytes::from_static(body.as_bytes())).await).await }
        };
        let names = |cfg: &EvaConfig| tools(cfg, &db).iter().map(|t| t.name().to_owned()).collect::<Vec<_>>();
        assert_eq!(names(&cfg), ["read_page", "search_web"]);
        let (status, shown) = get().await;
        assert_eq!((status, shown["sources"].as_str()), (StatusCode::OK, Some("auto")));
        assert_eq!(shown["order"], json!(["DuckDuckGo", "Parallel", "Keenable", "Exa"]));

        let (_, shown) = put(r#"{"sources":"parallel","searxng_url":"http://127.0.0.1:8080/"}"#).await;
        assert_eq!(shown["order"], json!(["Parallel", "SearXNG", "DuckDuckGo", "Keenable", "Exa"]));
        let (status, _) = put(r#"{"sources":"off"}"#).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(names(&cfg), ["read_page"]);
        for (bad, says) in [
            (r#"{"sources":"bing"}"#, "Choose auto"),
            (r#"{"sources":"auto","searxng_url":"localhost"}"#, "http://127.0.0.1:8080"),
            (r#"{"sources":"searxng"}"#, "Add the address"),
        ] {
            let (status, answer) = put(bad).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert!(answer["error"].as_str().unwrap().contains(says), "{answer}");
        }
        assert_eq!(names(&cfg), ["read_page"], "a refused change changes nothing");
        let mut closed = EvaConfig::default();
        closed.web.enabled = false;
        put(r#"{"sources":"auto"}"#).await;
        assert!(names(&closed).is_empty());
    }
}

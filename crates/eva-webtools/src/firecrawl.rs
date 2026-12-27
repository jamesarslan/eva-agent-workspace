//! Firecrawl API v2 backend (`POST /v2/scrape` and `POST /v2/search`).

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::backend::{PageContent, WebBackend};
use crate::config::{FirecrawlConfig, WebConfig};
use crate::error::WebError;
use crate::net::{HostResolver, HttpMethod, HttpRequest, HttpTransport, SystemResolver, UreqTransport};
use crate::safety::{validate_service_url, validate_url};
use crate::search::{SearchAsk, SearchResult, SearchSource, SourceId};

/// Backend that delegates page reading and web search to a Firecrawl-compatible v2 service.
pub struct FirecrawlBackend {
    service: FirecrawlConfig,
    config: WebConfig,
    resolver: Arc<dyn HostResolver>,
    transport: Arc<dyn HttpTransport>,
    max_age: Option<Duration>,
}

impl FirecrawlBackend {
    /// Create a backend using the system resolver and `ureq` HTTP transport.
    pub fn new(service: FirecrawlConfig, config: WebConfig) -> Self {
        Self::with_network(
            service,
            config,
            Arc::new(SystemResolver),
            Arc::new(UreqTransport),
        )
    }

    /// Create a backend with custom injectable network dependencies (for tests).
    pub fn with_network(
        service: FirecrawlConfig,
        config: WebConfig,
        resolver: Arc<dyn HostResolver>,
        transport: Arc<dyn HttpTransport>,
    ) -> Self {
        Self {
            service,
            config,
            resolver,
            transport,
            max_age: None,
        }
    }

    /// Ask the service for a page that it read at most this long ago. It keeps pages for days
    /// otherwise, which would hide a change.
    pub fn no_older_than(mut self, age: Duration) -> Self {
        self.max_age = Some(age);
        self
    }

    fn endpoint_url(&self, path: &str) -> Result<String, WebError> {
        let base = validate_service_url(&self.service.base_url)?;
        let base_str = base.as_str().trim_end_matches('/');
        Ok(format!("{base_str}{path}"))
    }

    fn post_json<Req: Serialize, Resp: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        payload: &Req,
        timeout: Duration,
    ) -> Result<Resp, WebError> {
        let endpoint = self.endpoint_url(path)?;
        let body =
            serde_json::to_vec(payload).map_err(|e| WebError::InvalidResponse(e.to_string()))?;

        let mut headers = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Accept".to_string(), "application/json".to_string()),
            ("User-Agent".to_string(), self.config.user_agent.clone()),
        ];
        if let Some(ref key) = self.service.api_key {
            headers.push((
                "Authorization".to_string(),
                format!("Bearer {}", key.expose()),
            ));
        }

        let req = HttpRequest {
            method: HttpMethod::Post,
            url: endpoint,
            headers,
            body: Some(body),
            timeout,
            max_response_bytes: self.config.max_response_bytes,
            resolved_addrs: None,
        };

        let resp = self.transport.send(req)?;
        if !(200..300).contains(&resp.status) {
            let msg = extract_error_message(&resp.body);
            return Err(WebError::HttpStatus {
                status: resp.status,
                message: msg,
            });
        }

        serde_json::from_slice(&resp.body)
            .map_err(|e| WebError::InvalidResponse(format!("invalid JSON from service: {e}")))
    }
}

impl WebBackend for FirecrawlBackend {
    fn read_page(&self, url: &str) -> Result<PageContent, WebError> {
        // Validate the target URL before asking the Firecrawl service to fetch it so a web
        // page cannot trick Eva into scraping internal/private network services.
        let validated = validate_url(url, &self.config.hosts(), self.resolver.as_ref())?;
        let target_url = validated.url.as_str().to_string();

        let req = ScrapeRequest {
            url: &target_url,
            formats: &["markdown"],
            only_main_content: true,
            max_age: self.max_age.map(|age| age.as_millis() as u64),
        };
        let resp: ScrapeResponse = self.post_json("/v2/scrape", &req, self.config.timeout)?;

        if !resp.success {
            let msg = resp
                .error
                .unwrap_or_else(|| "scrape request failed".to_string());
            return Err(WebError::ServiceError(short_error(&msg)));
        }

        let data = resp
            .data
            .ok_or_else(|| WebError::InvalidResponse("missing 'data' field in scrape reply".into()))?;
        let metadata = data.metadata.unwrap_or_default();
        // The API can return HTTP 200 for a completed scrape of an error page.
        // Reject that page before the reader caches or quotes it.
        if let Some(status) = metadata.status_code.filter(|s| !(200..300).contains(s)) {
            return Err(WebError::HttpStatus {
                status,
                message: "The requested page could not be read.".into(),
            });
        }
        if let Some(err) = metadata.error.filter(|e| !e.trim().is_empty()) {
            return Err(WebError::ServiceError(short_error(&err)));
        }

        let final_url = metadata
            .source_url
            .or(metadata.url)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(target_url);

        let title = metadata
            .title
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());

        let markdown = data.markdown.ok_or_else(|| {
            WebError::InvalidResponse("The service omitted the requested Markdown.".into())
        })?;
        Ok(PageContent {
            title,
            final_url,
            markdown,
        })
    }
}

impl SearchSource for FirecrawlBackend {
    fn id(&self) -> SourceId {
        SourceId::Firecrawl
    }

    fn search(&self, ask: &SearchAsk<'_>) -> Result<Vec<SearchResult>, WebError> {
        let req = SearchRequest {
            query: ask.query,
            limit: ask.limit.max(1),
            tbs: ask.recent.then_some("qdr:w"),
        };
        let resp: SearchResponse = self.post_json("/v2/search", &req, ask.timeout.min(self.config.timeout))?;

        if !resp.success {
            let msg = resp
                .error
                .unwrap_or_else(|| "search request failed".to_string());
            return Err(WebError::ServiceError(short_error(&msg)));
        }

        let items = match resp.data {
            Some(SearchData::Categorized { web }) => web,
            Some(SearchData::Flat(items)) => items,
            None => return Err(WebError::InvalidResponse("Missing search data.".into())),
        };

        let tidy = |item: SearchItem| {
            let summary = item.description.or(item.snippet).unwrap_or_default();
            SearchResult::tidy(item.title.as_deref().unwrap_or(""), &item.url, &summary, item.date.as_deref())
        };
        Ok(items.into_iter().filter_map(tidy).take(ask.limit).collect())
    }
}

#[derive(Serialize)]
struct ScrapeRequest<'a> {
    url: &'a str,
    formats: &'a [&'a str],
    #[serde(rename = "onlyMainContent")]
    only_main_content: bool,
    #[serde(rename = "maxAge", skip_serializing_if = "Option::is_none")]
    max_age: Option<u64>,
}

#[derive(Deserialize)]
struct ScrapeResponse {
    #[serde(default)]
    success: bool,
    error: Option<String>,
    data: Option<ScrapeData>,
}

#[derive(Deserialize)]
struct ScrapeData {
    markdown: Option<String>,
    metadata: Option<ScrapeMetadata>,
}

#[derive(Default, Deserialize)]
struct ScrapeMetadata {
    title: Option<String>,
    #[serde(rename = "statusCode")]
    status_code: Option<u16>,
    #[serde(rename = "sourceURL")]
    source_url: Option<String>,
    url: Option<String>,
    error: Option<String>,
}

#[derive(Serialize)]
struct SearchRequest<'a> {
    query: &'a str,
    limit: usize,
    /// Google's word for "the past week".
    #[serde(skip_serializing_if = "Option::is_none")]
    tbs: Option<&'a str>,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    success: bool,
    error: Option<String>,
    data: Option<SearchData>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SearchData {
    Categorized {
        #[serde(default)]
        web: Vec<SearchItem>,
    },
    Flat(Vec<SearchItem>),
}

#[derive(Deserialize)]
struct SearchItem {
    #[serde(default)]
    url: String,
    title: Option<String>,
    description: Option<String>,
    snippet: Option<String>,
    date: Option<String>,
}

fn extract_error_message(body: &[u8]) -> String {
    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(body) {
        if let Some(err) = val.get("error").and_then(|v| v.as_str()) {
            return short_error(err);
        }
        if let Some(msg) = val.get("message").and_then(|v| v.as_str()) {
            return short_error(msg);
        }
    }
    short_error(&String::from_utf8_lossy(body))
}

fn short_error(text: &str) -> String {
    let mut chars = text.trim().chars();
    let mut message: String = chars.by_ref().take(200).collect();
    if chars.next().is_some() {
        message.push('…');
    }
    message
}

#[test]
fn localized_errors_are_truncated_at_character_boundaries() {
    let text = "猫".repeat(220);
    let json = serde_json::json!({"error": text}).to_string();
    for body in [text, json] {
        assert_eq!(extract_error_message(body.as_bytes()), format!("{}…", "猫".repeat(200)));
    }
}

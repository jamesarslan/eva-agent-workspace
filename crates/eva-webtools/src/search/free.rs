//! Search sources that answer without a key or an account. Eva says who it is in every request and
//! never works around a refusal: a robot check or a limit sends the question to the next source.

use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};
use url::Url;

use super::{SearchAsk, SearchResult, SearchSource, SourceId};
use crate::config::WebConfig;
use crate::error::WebError;
use crate::html::{class_texts, ClassText};
use crate::net::{HostResolver, HttpMethod, HttpRequest, HttpResponse, HttpTransport};
use crate::safety::validate_url;

const DUCKDUCKGO: &str = "https://html.duckduckgo.com/html/";
const PARALLEL: &str = "https://search.parallel.ai/mcp";
const KEENABLE: &str = "https://api.keenable.ai/v1/search/public";
const EXA: &str = "https://mcp.exa.ai/mcp";

/// The network parts every source shares.
#[derive(Clone)]
pub struct Net {
    resolver: Arc<dyn HostResolver>,
    transport: Arc<dyn HttpTransport>,
    user_agent: String,
    max_bytes: usize,
}

impl Net {
    pub fn new(config: &WebConfig, resolver: Arc<dyn HostResolver>, transport: Arc<dyn HttpTransport>) -> Self {
        Self { resolver, transport, user_agent: config.user_agent.clone(), max_bytes: config.max_response_bytes }
    }

    /// GET from a service the owner set up, wherever it runs.
    pub(super) fn get_own(&self, url: Url, timeout: Duration) -> Result<HttpResponse, WebError> {
        self.send(HttpMethod::Get, url, None, &[], timeout, None)
    }

    /// Ask a public service. The address is checked like a page address and pinned.
    fn public(
        &self,
        method: HttpMethod,
        url: &str,
        body: Option<Value>,
        headers: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<HttpResponse, WebError> {
        let checked = validate_url(url, &[], self.resolver.as_ref())?;
        self.send(method, checked.url, body, headers, timeout, Some(checked.resolved))
    }

    fn send(
        &self,
        method: HttpMethod,
        url: Url,
        body: Option<Value>,
        headers: &[(&str, &str)],
        timeout: Duration,
        resolved_addrs: Option<Vec<std::net::SocketAddr>>,
    ) -> Result<HttpResponse, WebError> {
        let mut all = vec![("User-Agent".to_owned(), self.user_agent.clone())];
        if body.is_some() {
            all.push(("Content-Type".to_owned(), "application/json".to_owned()));
        }
        all.extend(headers.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        self.transport.send(HttpRequest {
            method,
            url: url.into(),
            headers: all,
            body: body.map(|b| b.to_string().into_bytes()),
            timeout,
            max_response_bytes: self.max_bytes,
            resolved_addrs,
        })
    }

    pub(super) fn json<T: for<'de> Deserialize<'de>>(response: &HttpResponse) -> Result<T, WebError> {
        if response.status != 200 {
            return Err(WebError::HttpStatus { status: response.status, message: String::new() });
        }
        serde_json::from_slice(&response.body).map_err(|e| WebError::InvalidResponse(e.to_string()))
    }

    /// Call one tool of a public MCP server and return its text.
    fn mcp_text(&self, url: &str, tool: &str, arguments: Value, timeout: Duration) -> Result<String, WebError> {
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":arguments}});
        let accept = [("Accept", "application/json, text/event-stream")];
        let response = self.public(HttpMethod::Post, url, Some(call), &accept, timeout)?;
        if response.status != 200 {
            return Err(WebError::HttpStatus { status: response.status, message: String::new() });
        }
        let body = response.body_text();
        // The same answer comes as plain JSON or as one server-sent event.
        let reply: McpReply = body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .chain([body.as_str()])
            .find_map(|text| serde_json::from_str(text.trim()).ok())
            .ok_or_else(|| WebError::InvalidResponse("no tool result".into()))?;
        let text = reply.result.as_ref().and_then(|r| r.content.iter().find_map(|c| c.text.clone())).unwrap_or_default();
        // Without a key the only refusals are limits, told as a tool error.
        match reply.result {
            Some(result) if !result.is_error => Ok(text),
            _ => Err(WebError::Limited("is at its limit for free searches".into())),
        }
    }
}

#[derive(Deserialize)]
struct McpReply {
    result: Option<McpResult>,
    #[serde(rename = "error")]
    _error: Option<Value>,
}

#[derive(Deserialize)]
struct McpResult {
    #[serde(default)]
    content: Vec<McpContent>,
    #[serde(default, rename = "isError")]
    is_error: bool,
}

#[derive(Deserialize)]
struct McpContent {
    text: Option<String>,
}

/// DuckDuckGo's page for browsers without scripts.
pub struct DuckDuckGo(Net);

impl DuckDuckGo {
    pub fn new(net: Net) -> Self {
        Self(net)
    }
}

impl SearchSource for DuckDuckGo {
    fn id(&self) -> SourceId {
        SourceId::DuckDuckGo
    }

    fn search(&self, ask: &SearchAsk<'_>) -> Result<Vec<SearchResult>, WebError> {
        let mut url = Url::parse(DUCKDUCKGO).map_err(|e| WebError::InvalidUrl(e.to_string()))?;
        url.query_pairs_mut().append_pair("q", ask.query);
        if ask.recent {
            url.query_pairs_mut().append_pair("df", "w");
        }
        let accept = [("Accept", "text/html")];
        let response = self.0.public(HttpMethod::Get, url.as_str(), None, &accept, ask.timeout)?;
        // It answers 202 and other codes with a robot check.
        if response.status != 200 {
            return Err(WebError::Limited(format!("does not answer Eva right now (HTTP {})", response.status)));
        }
        let page = response.body_text();
        let results = duckduckgo_results(&page, ask.limit);
        if !results.is_empty() || page.contains("no-results") {
            return Ok(results);
        }
        if ["challenge-form", "anomaly-modal", "g-recaptcha", "are you a human"].iter().any(|mark| page.contains(mark)) {
            return Err(WebError::Limited("asked for a robot check".into()));
        }
        Err(WebError::InvalidResponse("no result list".into()))
    }
}

fn duckduckgo_results(page: &str, limit: usize) -> Vec<SearchResult> {
    let mut results: Vec<SearchResult> = Vec::new();
    for ClassText { class, href, text } in class_texts(page, "a", &["result__a", "result__snippet"]) {
        if class == "result__a" {
            if results.len() == limit {
                break;
            }
            results.extend(target(&href).and_then(|url| SearchResult::tidy(&text, &url, "", None)));
        } else if let Some(last) = results.last_mut().filter(|r| r.summary.is_empty() && target(&href).as_deref() == Some(&r.url)) {
            last.summary = text.split_whitespace().collect::<Vec<_>>().join(" ");
        }
    }
    results
}

/// The address behind DuckDuckGo's own link. Advertisements have none.
fn target(href: &str) -> Option<String> {
    let url = Url::parse(DUCKDUCKGO).ok()?.join(href).ok()?;
    if !url.host_str()?.ends_with("duckduckgo.com") {
        return Some(url.into());
    }
    url.query_pairs().find(|(key, _)| key == "uddg").map(|(_, value)| value.into_owned())
}

/// Parallel's public search server.
pub struct Parallel(Net);

impl Parallel {
    pub fn new(net: Net) -> Self {
        Self(net)
    }
}

#[derive(Deserialize)]
struct ParallelReply {
    results: Vec<ParallelHit>,
}

#[derive(Deserialize)]
struct ParallelHit {
    #[serde(default)]
    url: String,
    title: Option<String>,
    publish_date: Option<String>,
    #[serde(default)]
    excerpts: Vec<String>,
}

impl SearchSource for Parallel {
    fn id(&self) -> SourceId {
        SourceId::Parallel
    }

    fn search(&self, ask: &SearchAsk<'_>) -> Result<Vec<SearchResult>, WebError> {
        let wish = objective(ask);
        let text = self.0.mcp_text(PARALLEL, "web_search", json!({"objective":wish,"search_queries":[ask.query]}), ask.timeout)?;
        let reply: ParallelReply = serde_json::from_str(&text).map_err(|e| WebError::InvalidResponse(e.to_string()))?;
        let tidy = |h: ParallelHit| {
            let summary = plain(h.excerpts.first().map_or("", String::as_str));
            SearchResult::tidy(h.title.as_deref().unwrap_or(""), &h.url, &summary, h.publish_date.as_deref())
        };
        Ok(reply.results.into_iter().filter_map(tidy).take(ask.limit).collect())
    }
}

/// These services read the question as a sentence, so the wish for new pages goes into it.
fn objective(ask: &SearchAsk<'_>) -> String {
    if ask.recent { format!("{} (published in the past week)", ask.query) } else { ask.query.to_owned() }
}

/// Keenable's public search.
pub struct Keenable(Net);

impl Keenable {
    pub fn new(net: Net) -> Self {
        Self(net)
    }
}

#[derive(Deserialize)]
struct KeenableReply {
    results: Vec<KeenableHit>,
}

#[derive(Deserialize)]
struct KeenableHit {
    #[serde(default)]
    url: String,
    title: Option<String>,
    description: Option<String>,
    snippet: Option<String>,
    published_at: Option<String>,
}

impl SearchSource for Keenable {
    fn id(&self) -> SourceId {
        SourceId::Keenable
    }

    fn search(&self, ask: &SearchAsk<'_>) -> Result<Vec<SearchResult>, WebError> {
        let body = json!({"query":objective(ask),"max_results":ask.limit});
        let who = [("X-Keenable-Title", "Eva"), ("Accept", "application/json")];
        let reply: KeenableReply = Net::json(&self.0.public(HttpMethod::Post, KEENABLE, Some(body), &who, ask.timeout)?)?;
        let tidy = |h: KeenableHit| {
            let words = h.description.filter(|d| !d.trim().is_empty()).or(h.snippet).unwrap_or_default();
            SearchResult::tidy(h.title.as_deref().unwrap_or(""), &h.url, &plain(&words), h.published_at.as_deref())
        };
        Ok(reply.results.into_iter().filter_map(tidy).take(ask.limit).collect())
    }
}

/// Exa's public search server. Last, because it allows only a few searches without an account.
pub struct Exa(Net);

impl Exa {
    pub fn new(net: Net) -> Self {
        Self(net)
    }
}

impl SearchSource for Exa {
    fn id(&self) -> SourceId {
        SourceId::Exa
    }

    fn search(&self, ask: &SearchAsk<'_>) -> Result<Vec<SearchResult>, WebError> {
        let text = self.0.mcp_text(EXA, "web_search_exa", json!({"query":objective(ask),"numResults":ask.limit}), ask.timeout)?;
        Ok(exa_results(&text, ask.limit))
    }
}

/// Blocks of `Title:`, `URL:`, `Published:` and then the excerpt, one after the other.
fn exa_results(text: &str, limit: usize) -> Vec<SearchResult> {
    let block = |block: &str| {
        let field = |name: &str| block.lines().find_map(|line| line.trim().strip_prefix(name)).map(str::trim);
        let excerpt = block.split_once("Highlights:").or_else(|| block.split_once("Text:")).map_or("", |(_, rest)| rest);
        SearchResult::tidy(field("Title:").unwrap_or(""), field("URL:")?, &plain(excerpt), field("Published:"))
    };
    text.split("\n---\n").filter_map(block).take(limit).collect()
}

/// The start of an excerpt as one line of plain words, without Markdown marks and cut marks.
fn plain(excerpt: &str) -> String {
    let lines = excerpt.lines().map(|l| l.trim().trim_start_matches(['#', '>', '*', '-', ' '])).filter(|l| {
        !l.is_empty() && *l != "..." && !l.trim_end_matches('.').chars().all(|c| c.is_ascii_digit())
    });
    lines.collect::<Vec<_>>().join(" ").replace("**", "").chars().take(600).collect()
}

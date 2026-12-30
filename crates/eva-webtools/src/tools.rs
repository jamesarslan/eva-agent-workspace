//! Harness `Tool` implementations (`read_page` and `search_web`) and tool factory.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use eva_harness::{Tool, ToolContext, ToolKind, ToolOutput};
use serde_json::{json, Value};

use crate::backend::WebBackend;
use crate::cache::PageCache;
use crate::config::{WebConfig, DEFAULT_SEARCH_LIMIT, MAX_SEARCH_LIMIT};
use crate::fallback::FallbackBackend;
use crate::firecrawl::FirecrawlBackend;
use crate::pages::{PageObserver, SeenPage};
use crate::paging::{find_passages, format_two_line_summary, paginate_markdown, wrap_untrusted_web_data};
use crate::search::{SearchAnswer, SearchChain};

/// Harness tool that fetches a web page and returns it as clean Markdown with paging.
pub struct ReadPageTool {
    backend: Arc<dyn WebBackend>,
    cache: Arc<PageCache>,
    default_max_words: usize,
    seen: Option<PageObserver>,
}

impl ReadPageTool {
    /// Construct a `read_page` tool backed by `backend` and `cache`.
    pub fn new(
        backend: Arc<dyn WebBackend>,
        cache: Arc<PageCache>,
        default_max_words: usize,
    ) -> Self {
        Self {
            backend,
            cache,
            default_max_words: default_max_words.max(1),
            seen: None,
        }
    }

    /// Tell `seen` about every page that was read.
    pub fn watched(mut self, seen: Option<PageObserver>) -> Self {
        self.seen = seen;
        self
    }
}

impl Tool for ReadPageTool {
    fn name(&self) -> &str {
        "read_page"
    }

    fn description(&self) -> &str {
        "Open a known URL or verify a search result. Returns the title, final URL and main text as Markdown. Use offset to read more."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "The http or https address of the web page to read."
                },
                "find": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 120,
                    "description": "Locate a term or phrase in the page, ignoring case. Returns up to six short passages with their word offsets. Use for specific findings or tables instead of repeating a full read."
                },
                "offset": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "Optional word offset to continue reading from a previous call."
                },
                "max_words": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Optional maximum number of words to return in this slice."
                }
            },
            "required": ["url"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        let url = args.get("url").and_then(Value::as_str).unwrap_or("?");
        match args.get("offset").and_then(Value::as_u64) {
            Some(off) if off > 0 => format!("read page {url} (offset {off})"),
            _ => format!("read page {url}"),
        }
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        if ctx.cancel.load(Ordering::Relaxed) {
            return ToolOutput::err("cancelled before fetching web page");
        }

        let raw_url = match args.get("url").and_then(Value::as_str) {
            Some(u) if !u.trim().is_empty() => u.trim(),
            _ => return ToolOutput::err("missing or empty 'url'"),
        };

        let offset = args
            .get("offset")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(0);

        let max_words = args
            .get("max_words")
            .and_then(Value::as_u64)
            .map(|n| (n as usize).max(1))
            .unwrap_or(self.default_max_words);

        let find = match args.get("find") {
            None => None,
            Some(Value::String(term)) if !term.trim().is_empty() && term.chars().count() <= 120 => Some(term.as_str()),
            _ => return ToolOutput::err("Use a word or phrase of up to 120 characters for 'find'."),
        };

        let page = if let Some(cached) = self.cache.get(raw_url) {
            cached
        } else {
            match self.backend.read_page(raw_url) {
                Ok(fetched) => {
                    self.cache.insert(raw_url.to_string(), fetched.clone());
                    fetched
                }
                Err(err) => return ToolOutput::err(err.to_string()),
            }
        };

        if let Some(seen) = &self.seen {
            seen(SeenPage {
                url: page.final_url.clone(),
                asked: (page.final_url != raw_url).then(|| raw_url.to_string()),
                title: page.title.clone().unwrap_or_default(),
                opened: true,
            });
        }

        let paged = match find {
            Some(term) => find_passages(&page.markdown, term, offset, max_words),
            None => paginate_markdown(&page.markdown, offset, max_words),
        };

        let mut body = String::new();
        if let Some(ref title) = page.title {
            body.push_str(&format!("Title: {title}\n"));
        }
        body.push_str(&format!("URL: {}\n\n", page.final_url));

        if paged.total_words == 0 {
            body.push_str("(page contained no readable text)");
        } else if offset >= paged.total_words {
            body.push_str(&format!(
                "(offset {offset} is past the end of the page, which has {} words)",
                paged.total_words
            ));
        } else {
            body.push_str(&paged.text);
            if let Some(next_offset) = paged.next_offset {
                body.push_str(&format!(
                    "\n\n[{} words omitted ({} of {} words shown). Call read_page with offset={} to read the next part.]",
                    paged.remaining_words, paged.shown_words, paged.total_words, next_offset
                ));
            }
        }

        let framed = wrap_untrusted_web_data(&body);
        let summary = match page.title {
            Some(ref t) => format!("read \"{t}\" ({} words)", paged.shown_words),
            None => format!("read {} ({} words)", page.final_url, paged.shown_words),
        };
        ToolOutput::ok(framed, summary)
    }
}

/// What a caller hears when there is no `search_web` to call.
pub const SEARCH_OFF: &str = "Web search is switched off in Eva, or limited to a search service that is not set up. The owner can change this in Settings under Web search, or with `eva settings set web.search`. Pages with a known address can still be read.";

/// Harness tool that searches the web and returns a short list of results.
pub struct SearchWebTool {
    chain: SearchChain,
    seen: Option<PageObserver>,
}

impl SearchWebTool {
    /// Construct a `search_web` tool that asks the sources of `chain`.
    pub fn new(chain: SearchChain) -> Self {
        Self { chain, seen: None }
    }

    /// Tell `seen` about every page that a search named.
    pub fn watched(mut self, seen: Option<PageObserver>) -> Self {
        self.seen = seen;
        self
    }
}

impl Tool for SearchWebTool {
    fn name(&self) -> &str {
        "search_web"
    }

    fn description(&self) -> &str {
        "Find public sources with a short query. Set recent to true for news. Open useful results with read_page before citing them. Keep private details out of queries."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "The search question or keywords, in the language of the pages you want."
                },
                "recent": {
                    "type": "boolean",
                    "description": "True for news and other questions about the last days: only pages of about the past week."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_SEARCH_LIMIT,
                    "description": "Optional maximum number of results to return (default 5, max 20)."
                }
            },
            "required": ["query"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        let query = args.get("query").and_then(Value::as_str).unwrap_or("?");
        format!("search web for \"{query}\"")
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        if ctx.cancel.load(Ordering::Relaxed) {
            return ToolOutput::err("cancelled before searching the web");
        }

        let query = match args.get("query").and_then(Value::as_str) {
            Some(q) if !q.trim().is_empty() => q.trim(),
            _ => return ToolOutput::err("missing or empty 'query'"),
        };
        let recent = args.get("recent").and_then(Value::as_bool).unwrap_or(false);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|n| (n as usize).clamp(1, MAX_SEARCH_LIMIT))
            .unwrap_or(DEFAULT_SEARCH_LIMIT);

        match self.chain.search(query, limit, recent, &|| ctx.cancel.load(Ordering::Relaxed)) {
            Ok(answer) => {
                if let Some(seen) = &self.seen {
                    for found in &answer.results {
                        seen(SeenPage { url: found.url.clone(), asked: None, title: found.title.clone(), opened: false });
                    }
                }
                let from = answer.source.map(|s| format!(" from {}", s.title())).unwrap_or_default();
                let summary = format!("{} web result(s) for \"{query}\"{from}", answer.results.len());
                ToolOutput::ok(wrap_untrusted_web_data(&listing(query, &answer)), summary)
            }
            Err(err) => ToolOutput::err(err.to_string()),
        }
    }
}

fn listing(query: &str, answer: &SearchAnswer) -> String {
    let mut body = String::new();
    if let Some(source) = answer.source {
        body.push_str(&format!("Source: {}\n", source.title()));
    }
    for (id, why) in &answer.missed {
        body.push_str(&format!("({} {why}.)\n", id.title()));
    }
    if answer.results.is_empty() {
        body.push_str(&format!("No web results found for \"{query}\"."));
    }
    for (idx, item) in answer.results.iter().enumerate() {
        body.push_str(&format!("{}. {}\n   URL: {}\n", idx + 1, item.title, item.url));
        if let Some(date) = &item.date {
            body.push_str(&format!("   Date: {date}\n"));
        }
        for line in format_two_line_summary(&item.summary).lines() {
            body.push_str(&format!("   {line}\n"));
        }
    }
    body.trim_end().to_owned()
}

/// Build the configured harness tools from `WebConfig`: always `read_page`, and `search_web`
/// unless the owner switched search off.
pub fn build_tools(config: WebConfig) -> Vec<Box<dyn Tool>> {
    let cache = Arc::new(PageCache::new(config.cache_ttl, config.cache_capacity));
    build_tools_with_cache(config, cache)
}

/// What `read_page` reads with, for a look that has to see the page as it is now.
pub fn fresh_reader(config: &WebConfig) -> Arc<dyn WebBackend> {
    if config.kitesurf.is_some() { return reader(config); }
    const MINUTE: std::time::Duration = std::time::Duration::from_secs(60);
    match config.firecrawl.clone() {
        Some(service) => Arc::new(FirecrawlBackend::new(service, config.clone()).no_older_than(MINUTE)),
        None => Arc::new(FallbackBackend::new(config.clone())),
    }
}

/// As [`build_tools`], and `seen` hears which pages were found and read.
pub fn build_tools_watched(config: WebConfig, seen: PageObserver) -> Vec<Box<dyn Tool>> {
    let cache = Arc::new(PageCache::new(config.cache_ttl, config.cache_capacity));
    let chain = SearchChain::from_config(&config);
    tools_of(reader(&config), cache, config.max_words, chain, Some(seen))
}

/// As [`build_tools`], with pages kept in a cache that outlives the tools.
pub fn build_tools_with_cache(config: WebConfig, cache: Arc<PageCache>) -> Vec<Box<dyn Tool>> {
    build_tools_with(reader(&config), cache, config.max_words, SearchChain::from_config(&config))
}

fn reader(config: &WebConfig) -> Arc<dyn WebBackend> {
    if let Some(hosted) = &config.kitesurf {
        return Arc::new(hosted.reader(config));
    }
    match config.firecrawl.clone() {
        Some(service) => Arc::new(FirecrawlBackend::new(service, config.clone())),
        None => Arc::new(FallbackBackend::new(config.clone())),
    }
}

/// Build the harness tools with an explicit reader, cache and search chain.
pub fn build_tools_with(
    backend: Arc<dyn WebBackend>,
    cache: Arc<PageCache>,
    default_max_words: usize,
    chain: Option<SearchChain>,
) -> Vec<Box<dyn Tool>> {
    tools_of(backend, cache, default_max_words, chain, None)
}

fn tools_of(
    backend: Arc<dyn WebBackend>,
    cache: Arc<PageCache>,
    default_max_words: usize,
    chain: Option<SearchChain>,
    seen: Option<PageObserver>,
) -> Vec<Box<dyn Tool>> {
    let read = ReadPageTool::new(backend, cache, default_max_words).watched(seen.clone());
    let mut tools: Vec<Box<dyn Tool>> = vec![Box::new(read)];
    tools.extend(chain.map(|chain| Box::new(SearchWebTool::new(chain).watched(seen)) as Box<dyn Tool>));
    tools
}

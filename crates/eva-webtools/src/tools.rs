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
use crate::paging::{find_passages, format_two_line_summary, paginate_markdown, wrap_untrusted_web_data};

/// Harness tool that fetches a web page and returns it as clean Markdown with paging.
pub struct ReadPageTool {
    backend: Arc<dyn WebBackend>,
    cache: Arc<PageCache>,
    default_max_words: usize,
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
        }
    }
}

impl Tool for ReadPageTool {
    fn name(&self) -> &str {
        "read_page"
    }

    fn description(&self) -> &str {
        "Read a web page and return its main text as Markdown, with title, final address after redirects, and paging support."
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

/// Harness tool that searches the web and returns a short list of results.
pub struct SearchWebTool {
    backend: Arc<dyn WebBackend>,
}

impl SearchWebTool {
    /// Construct a `search_web` tool backed by `backend`.
    pub fn new(backend: Arc<dyn WebBackend>) -> Self {
        Self { backend }
    }
}

impl Tool for SearchWebTool {
    fn name(&self) -> &str {
        "search_web"
    }

    fn description(&self) -> &str {
        "Search the web for a question and return a short list of titles, addresses, and two-line summaries."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "The search question or keywords."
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

        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|n| (n as usize).clamp(1, MAX_SEARCH_LIMIT))
            .unwrap_or(DEFAULT_SEARCH_LIMIT);

        let results = match self.backend.search_web(query, limit) {
            Ok(r) => r,
            Err(err) => return ToolOutput::err(err.to_string()),
        };

        let mut body = String::new();
        if results.is_empty() {
            body.push_str(&format!("No web results found for \"{query}\"."));
        } else {
            for (idx, item) in results.iter().enumerate() {
                if idx > 0 {
                    body.push('\n');
                }
                body.push_str(&format!("{}. {}\n", idx + 1, item.title));
                body.push_str(&format!("   URL: {}\n", item.url));
                let summary = format_two_line_summary(&item.summary);
                if !summary.is_empty() {
                    for line in summary.lines() {
                        body.push_str(&format!("   {line}\n"));
                    }
                }
            }
            if body.ends_with('\n') {
                body.pop();
            }
        }

        let framed = wrap_untrusted_web_data(&body);
        let summary = format!("{} web result(s) for \"{query}\"", results.len());
        ToolOutput::ok(framed, summary)
    }
}

/// Build the configured harness tools from `WebConfig`.
///
/// Always registers `read_page`. Registers `search_web` only when a Firecrawl-compatible
/// search service is configured.
pub fn build_tools(config: WebConfig) -> Vec<Box<dyn Tool>> {
    let backend: Arc<dyn WebBackend> = match config.firecrawl.clone() {
        Some(service) => Arc::new(FirecrawlBackend::new(service, config.clone())),
        None => Arc::new(FallbackBackend::new(config.clone())),
    };
    build_tools_with_backend(backend, config)
}

/// Build the harness tools using a caller-supplied [`WebBackend`].
///
/// Always registers `read_page`, and registers `search_web` only if `backend.supports_search()`.
pub fn build_tools_with_backend(
    backend: Arc<dyn WebBackend>,
    config: WebConfig,
) -> Vec<Box<dyn Tool>> {
    let cache = Arc::new(PageCache::new(config.cache_ttl, config.cache_capacity));
    build_tools_with_backend_and_cache(backend, cache, config.max_words)
}

/// Build the harness tools with an explicit backend and cache (useful for tests).
pub fn build_tools_with_backend_and_cache(
    backend: Arc<dyn WebBackend>,
    cache: Arc<PageCache>,
    default_max_words: usize,
) -> Vec<Box<dyn Tool>> {
    let mut tools: Vec<Box<dyn Tool>> = Vec::new();
    tools.push(Box::new(ReadPageTool::new(
        Arc::clone(&backend),
        cache,
        default_max_words,
    )));
    if backend.supports_search() {
        tools.push(Box::new(SearchWebTool::new(backend)));
    }
    tools
}

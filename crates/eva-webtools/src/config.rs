//! Configuration types and redacted API key handling.

use std::fmt;
use std::time::Duration;

use crate::search::SearchChoice;

/// Default maximum words returned per `read_page` call.
pub const DEFAULT_MAX_WORDS: usize = 6_000;

/// Default maximum number of HTTP redirects followed.
pub const MAX_REDIRECTS: usize = 5;

/// Default network timeout for page and service requests.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);

/// Default maximum response body size in bytes (2 MiB).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

/// Default in-memory page cache duration (5 minutes).
pub const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(300);

/// Default maximum number of pages kept in the in-memory cache.
pub const DEFAULT_CACHE_CAPACITY: usize = 64;

/// Default number of search results returned by `search_web`.
pub const DEFAULT_SEARCH_LIMIT: usize = 5;

/// Maximum number of search results allowed per `search_web` call.
pub const MAX_SEARCH_LIMIT: usize = 20;

/// Secret API key wrapper that never leaks its value in `Debug` or `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    /// Wrap a raw API key string. Returns `None` if the key is empty or whitespace-only.
    pub fn new(raw: impl Into<String>) -> Option<Self> {
        let s = raw.into();
        if s.trim().is_empty() {
            None
        } else {
            Some(Self(s))
        }
    }

    /// Borrow the raw secret strictly for constructing an outbound `Authorization` header.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

impl fmt::Display for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// Configuration for a Firecrawl-compatible page-reading and search service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirecrawlConfig {
    /// Base URL of the service (for example `http://127.0.0.1:3002` or `https://api.example.com`).
    pub base_url: String,
    /// Optional bearer token sent in the `Authorization` header.
    pub api_key: Option<ApiKey>,
}

impl FirecrawlConfig {
    /// Create a configuration pointing at `base_url` with no API key.
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            api_key: None,
        }
    }

    /// Attach an optional API key. Empty/blank keys are ignored.
    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = ApiKey::new(key);
        self
    }
}

/// Top-level configuration for `eva-webtools`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebConfig {
    /// Optional hosted browser. Never set by a page or a tool call.
    pub kitesurf: Option<crate::kitesurf::Hosted>,
    /// Optional Firecrawl-compatible service. When `None`, `read_page` uses the
    /// built-in HTML fallback and `search_web` asks the other sources.
    pub firecrawl: Option<FirecrawlConfig>,
    /// Which sources `search_web` asks, and the owner's SearXNG.
    pub search: SearchChoice,
    /// Hostnames explicitly allowed even if they resolve to non-public addresses
    /// (for example loopback servers in tests or an explicitly trusted local host).
    pub allowed_hosts: Vec<String>,
    /// The person's full access. While it is on, pages of this computer and of the own network are read too.
    pub opened: eva_harness::Opened,
    /// Default word limit per `read_page` response.
    pub max_words: usize,
    /// Maximum number of HTTP redirects followed when fetching pages directly.
    pub max_redirects: usize,
    /// Per-request network timeout.
    pub timeout: Duration,
    /// Maximum response body size in bytes.
    pub max_response_bytes: usize,
    /// How long fetched pages stay in the in-memory cache.
    pub cache_ttl: Duration,
    /// Maximum number of cached pages kept in memory.
    pub cache_capacity: usize,
    /// User-Agent header sent by the built-in page reader and the search sources.
    pub user_agent: String,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            kitesurf: None,
            firecrawl: None,
            search: SearchChoice::default(),
            allowed_hosts: Vec::new(),
            opened: eva_harness::Opened::default(),
            max_words: DEFAULT_MAX_WORDS,
            max_redirects: MAX_REDIRECTS,
            timeout: DEFAULT_TIMEOUT,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            cache_ttl: DEFAULT_CACHE_TTL,
            cache_capacity: DEFAULT_CACHE_CAPACITY,
            user_agent: "eva-webtools/0.1".to_string(),
        }
    }
}

impl WebConfig {
    /// The names that may lead to an address that is not public.
    pub(crate) fn hosts(&self) -> std::borrow::Cow<'_, [String]> {
        if self.opened.everywhere() { vec![crate::safety::ANY.to_string()].into() } else { (&self.allowed_hosts[..]).into() }
    }

    /// Return a new configuration with `host` added to `allowed_hosts`.
    pub fn allow_host(mut self, host: impl Into<String>) -> Self {
        self.allowed_hosts.push(host.into());
        self
    }

    /// Configure a Firecrawl-compatible backend.
    pub fn with_firecrawl(mut self, firecrawl: FirecrawlConfig) -> Self {
        self.firecrawl = Some(firecrawl);
        self
    }

    /// Use the owner's saved choice for web search.
    pub fn with_search(mut self, search: SearchChoice) -> Self {
        self.search = search;
        self
    }
}

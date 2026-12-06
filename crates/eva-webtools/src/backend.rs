//! Backend trait and shared result types for web reading and search.

use crate::error::WebError;

/// A web page fetched and reduced to Markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageContent {
    /// Page title when available.
    pub title: Option<String>,
    /// Final address after redirects (or the requested address if unchanged).
    pub final_url: String,
    /// Clean Markdown representation of the page.
    pub markdown: String,
}

/// A single web search result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    /// Result title.
    pub title: String,
    /// Result web address.
    pub url: String,
    /// Short summary snippet (normalized to at most two lines by `search_web`).
    pub summary: String,
}

/// Backend capable of reading web pages and optionally searching the web.
pub trait WebBackend: Send + Sync {
    /// Fetch and return the page at `url` as clean Markdown.
    fn read_page(&self, url: &str) -> Result<PageContent, WebError>;

    /// Search the web for `query`, returning at most `limit` results.
    fn search_web(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, WebError>;

    /// Return `true` if this backend supports `search_web`.
    fn supports_search(&self) -> bool;
}

//! Backend trait and result type for web reading.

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

/// Backend that reads web pages.
pub trait WebBackend: Send + Sync {
    /// Fetch and return the page at `url` as clean Markdown.
    fn read_page(&self, url: &str) -> Result<PageContent, WebError>;
}

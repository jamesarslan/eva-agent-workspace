//! Built-in fallback backend for `read_page` when no external service is configured.

use std::sync::Arc;

use crate::backend::{PageContent, SearchResult, WebBackend};
use crate::config::WebConfig;
use crate::error::WebError;
use crate::html::html_to_markdown;
use crate::net::{
    fetch_with_redirects, HostResolver, HttpTransport, SystemResolver, UreqTransport,
};

/// Direct HTTP fetcher that reduces HTML pages to Markdown locally.
///
/// Does not support `search_web` (`supports_search() == false`).
pub struct FallbackBackend {
    config: WebConfig,
    resolver: Arc<dyn HostResolver>,
    transport: Arc<dyn HttpTransport>,
}

impl FallbackBackend {
    /// Create a fallback backend using the system resolver and `ureq` HTTP transport.
    pub fn new(config: WebConfig) -> Self {
        Self::with_network(config, Arc::new(SystemResolver), Arc::new(UreqTransport))
    }

    /// Create a fallback backend with custom injectable network dependencies (for tests).
    pub fn with_network(
        config: WebConfig,
        resolver: Arc<dyn HostResolver>,
        transport: Arc<dyn HttpTransport>,
    ) -> Self {
        Self {
            config,
            resolver,
            transport,
        }
    }
}

impl WebBackend for FallbackBackend {
    fn read_page(&self, url: &str) -> Result<PageContent, WebError> {
        let fetched = fetch_with_redirects(
            url,
            &self.config.allowed_hosts,
            self.config.max_redirects,
            self.config.timeout,
            self.config.max_response_bytes,
            &self.config.user_agent,
            self.resolver.as_ref(),
            self.transport.as_ref(),
        )?;

        if !(200..300).contains(&fetched.response.status) {
            return Err(WebError::HttpStatus {
                status: fetched.response.status,
                message: String::new(),
            });
        }

        let content_type = fetched
            .response
            .header("content-type")
            .unwrap_or("text/html")
            .to_ascii_lowercase();
        let body = fetched.response.body_text();

        if content_type.contains("text/plain") || content_type.contains("text/markdown") {
            return Ok(PageContent {
                title: None,
                final_url: fetched.final_url,
                markdown: body.trim().to_string(),
            });
        }

        let reduced = html_to_markdown(&body, Some(&fetched.final_url));
        Ok(PageContent {
            title: reduced.title,
            final_url: fetched.final_url,
            markdown: reduced.markdown,
        })
    }

    fn search_web(&self, _query: &str, _limit: usize) -> Result<Vec<SearchResult>, WebError> {
        Err(WebError::SearchUnsupported)
    }

    fn supports_search(&self) -> bool {
        false
    }
}

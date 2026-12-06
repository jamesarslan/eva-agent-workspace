//! Reading web pages and searching the web as harness tools, through a service the user chooses.
#![forbid(unsafe_code)]

pub mod backend;
pub mod cache;
pub mod config;
pub mod error;
pub mod fallback;
pub mod firecrawl;
pub mod html;
pub mod net;
pub mod paging;
pub mod safety;
pub mod tools;

pub use backend::{PageContent, SearchResult, WebBackend};
pub use cache::{ClockFn, PageCache};
pub use config::{
    ApiKey, FirecrawlConfig, WebConfig, DEFAULT_CACHE_CAPACITY, DEFAULT_CACHE_TTL,
    DEFAULT_MAX_RESPONSE_BYTES, DEFAULT_MAX_WORDS, DEFAULT_SEARCH_LIMIT, DEFAULT_TIMEOUT,
    MAX_REDIRECTS, MAX_SEARCH_LIMIT,
};
pub use error::WebError;
pub use fallback::FallbackBackend;
pub use firecrawl::FirecrawlBackend;
pub use html::{html_to_markdown, ReducedHtml};
pub use net::{
    fetch_with_redirects, FetchedResponse, HostResolver, HttpMethod, HttpRequest, HttpResponse,
    HttpTransport, SystemResolver, UreqTransport,
};
pub use paging::{
    format_two_line_summary, paginate_markdown, wrap_untrusted_web_data, PagedText,
    UNTRUSTED_DATA_NOTICE, WEB_BLOCK_END, WEB_BLOCK_START,
};
pub use safety::{is_host_allowed, is_public_ip, validate_url, ValidatedUrl};
pub use tools::{
    build_tools, build_tools_with_backend, build_tools_with_backend_and_cache, ReadPageTool,
    SearchWebTool,
};

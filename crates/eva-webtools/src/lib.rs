//! Reading web pages and searching the web as harness tools: with the owner's own service first,
//! and without a key otherwise.
#![forbid(unsafe_code)]

pub mod backend;
pub mod cache;
pub mod config;
pub mod error;
pub mod fallback;
pub mod firecrawl;
pub mod html;
mod kitesurf;
pub use kitesurf::KITESURF_KEYS;
pub mod net;
pub mod pages;
pub mod paging;
pub mod project_files;
pub mod safety;
pub mod served;
pub mod search;
pub mod tools;

pub use backend::{PageContent, WebBackend};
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
pub use pages::{PageObserver, SeenPage};
pub use paging::{
    format_two_line_summary, paginate_markdown, wrap_untrusted_web_data, PagedText,
    UNTRUSTED_DATA_NOTICE, WEB_BLOCK_END, WEB_BLOCK_START,
};
pub use safety::{file_in_address, is_host_allowed, is_public_ip, port_on_this_computer, public_page_candidate, validate_url, ValidatedUrl};
pub use search::{
    SearchAnswer, SearchAsk, SearchChain, SearchChoice, SearchResult, SearchSource, SearchUse, SourceId,
};
pub use tools::{
    build_tools, build_tools_watched, build_tools_with, build_tools_with_cache, fresh_reader, ReadPageTool, SearchWebTool, SEARCH_OFF,
};

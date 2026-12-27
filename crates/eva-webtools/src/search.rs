//! Web search as a chain: the owner's own search service first, then free sources that need no
//! key. A source that fails rests for a while and the next one is asked in the same call.

mod choice;
mod free;
mod searxng;

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::cache::ClockFn;
use crate::config::WebConfig;
use crate::error::WebError;
use crate::firecrawl::FirecrawlBackend;
use crate::net::{HostResolver, HttpTransport, SystemResolver, UreqTransport};

pub use choice::{SearchChoice, SearchUse, SourceId, SEARCH_FILE};
pub use free::{DuckDuckGo, Exa, Keenable, Parallel};
pub use searxng::Searxng;

/// The longest one `search_web` call may take, however many sources it asks.
pub const SEARCH_BUDGET: Duration = Duration::from_secs(25);
/// The longest wait for one free source.
const FREE_TIMEOUT: Duration = Duration::from_secs(8);
const LONGEST_TITLE: usize = 200;
const LONGEST_ADDRESS: usize = 2_000;

/// A single web search result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    /// Short summary (normalized to at most two lines by `search_web`).
    pub summary: String,
    /// The day the page says it was published, when the source tells it.
    pub date: Option<String>,
}

impl SearchResult {
    /// Tidy one raw result. `None` when its address is not a web address.
    pub(crate) fn tidy(title: &str, url: &str, summary: &str, date: Option<&str>) -> Option<Self> {
        let url = url.trim();
        let parsed = url::Url::parse(url).ok()?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() || url.len() > LONGEST_ADDRESS {
            return None;
        }
        let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let title: String = words(title).chars().take(LONGEST_TITLE).collect();
        Some(Self {
            title: if title.is_empty() { url.to_owned() } else { title },
            url: url.to_owned(),
            summary: words(summary),
            date: date.and_then(day),
        })
    }
}

/// `2026-12-20T08:00:00Z` and `2026-12-20` as `2026-12-20`; anything else is no date.
fn day(raw: &str) -> Option<String> {
    let day = raw.trim().get(..10)?;
    let shaped = day.bytes().enumerate().all(|(at, b)| if matches!(at, 4 | 7) { b == b'-' } else { b.is_ascii_digit() });
    shaped.then(|| day.to_owned())
}

/// What one source is asked.
#[derive(Debug, Clone, Copy)]
pub struct SearchAsk<'a> {
    pub query: &'a str,
    pub limit: usize,
    /// Only pages of about the past week, where the source can do that.
    pub recent: bool,
    pub timeout: Duration,
}

/// One place that answers searches.
pub trait SearchSource: Send + Sync {
    fn id(&self) -> SourceId;
    fn search(&self, ask: &SearchAsk<'_>) -> Result<Vec<SearchResult>, WebError>;
}

/// Which sources rest, and until when. Shared by every chain of a program, because the tools are
/// built again for every message.
#[derive(Default)]
pub struct Rests(Mutex<HashMap<SourceId, Rest>>);

struct Rest {
    address: Option<u64>,
    until: Instant,
}

impl Rests {
    fn shared() -> Arc<Self> {
        static SHARED: OnceLock<Arc<Rests>> = OnceLock::new();
        Arc::clone(SHARED.get_or_init(Arc::default))
    }

    // Keep one rest per source, even across address changes. The map's own
    // random seed lets us compare addresses without retaining URLs or keys.
    fn address(&self, url: &str) -> u64 {
        self.lock().hasher().hash_one(url.trim().trim_end_matches('/'))
    }

    fn until(&self, id: SourceId, address: Option<u64>, now: Instant) -> Option<Instant> {
        let rests = self.lock();
        let rest = rests.get(&id)?;
        (rest.address == address && rest.until > now).then_some(rest.until)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SourceId, Rest>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// How long a source that failed is left alone.
fn rest_after(error: &WebError) -> Duration {
    match error {
        WebError::Limited(_) | WebError::HttpStatus { status: 401..=403 | 429, .. } => Duration::from_secs(600),
        _ => Duration::from_secs(120),
    }
}
/// A source with no result where another one had some. Short: the question may just be unusual.
const REST_AFTER_EMPTY: Duration = Duration::from_secs(60);

/// The answer of the chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchAnswer {
    /// `None` when every source that was asked answered without a result.
    pub source: Option<SourceId>,
    pub results: Vec<SearchResult>,
    /// Sources asked before it, with what went wrong in a few words.
    pub missed: Vec<(SourceId, String)>,
}

/// The ordered sources of one `search_web` tool.
pub struct SearchChain {
    sources: Vec<Box<dyn SearchSource>>,
    addresses: HashMap<SourceId, u64>,
    rests: Arc<Rests>,
    clock: ClockFn,
}

impl SearchChain {
    /// A chain over the given sources with its own memory of who rests.
    pub fn new(sources: Vec<Box<dyn SearchSource>>, rests: Arc<Rests>, clock: ClockFn) -> Self {
        Self { sources, addresses: HashMap::new(), rests, clock }
    }

    /// The chain for a configuration, or `None` when search is off or has no source.
    pub fn from_config(config: &WebConfig) -> Option<Self> {
        Self::with_network(config, Arc::new(SystemResolver), Arc::new(UreqTransport), Rests::shared())
    }

    /// As [`Self::from_config`], with injectable network parts.
    pub fn with_network(
        config: &WebConfig,
        resolver: Arc<dyn HostResolver>,
        transport: Arc<dyn HttpTransport>,
        rests: Arc<Rests>,
    ) -> Option<Self> {
        let mut sources: Vec<Box<dyn SearchSource>> = Vec::new();
        let mut addresses = HashMap::new();
        for id in order(config) {
            let net = free::Net::new(config, Arc::clone(&resolver), Arc::clone(&transport));
            match id {
                SourceId::Searxng => {
                    addresses.insert(id, rests.address(&config.search.searxng_url));
                    sources.push(Box::new(Searxng::new(&config.search.searxng_url, net)));
                }
                SourceId::Firecrawl => {
                    let Some(service) = config.firecrawl.clone() else { continue };
                    addresses.insert(id, rests.address(&service.base_url));
                    sources.push(Box::new(FirecrawlBackend::with_network(
                        service,
                        config.clone(),
                        Arc::clone(&resolver),
                        Arc::clone(&transport),
                    )));
                }
                SourceId::DuckDuckGo => sources.push(Box::new(DuckDuckGo::new(net))),
                SourceId::Parallel => sources.push(Box::new(Parallel::new(net))),
                SourceId::Keenable => sources.push(Box::new(Keenable::new(net))),
                SourceId::Exa => sources.push(Box::new(Exa::new(net))),
            }
        }
        (!sources.is_empty()).then(|| Self { sources, addresses, rests, clock: Arc::new(Instant::now) })
    }

    /// The sources in the order they are asked.
    pub fn sources(&self) -> Vec<SourceId> {
        self.sources.iter().map(|s| s.id()).collect()
    }

    /// Ask one source after the other until one has results.
    pub fn search(
        &self,
        query: &str,
        limit: usize,
        recent: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<SearchAnswer, WebError> {
        let started = (self.clock)();
        let mut missed = Vec::new();
        let mut empty = Vec::new();
        for source in self.awake(started) {
            let left = SEARCH_BUDGET.saturating_sub((self.clock)().saturating_duration_since(started));
            if cancelled() || left < Duration::from_secs(1) {
                break;
            }
            let id = source.id();
            let ask = SearchAsk { query, limit, recent, timeout: left.min(if id.is_own() { left } else { FREE_TIMEOUT }) };
            match source.search(&ask) {
                Ok(results) if results.is_empty() => empty.push(id),
                Ok(mut results) => {
                    results.truncate(limit);
                    let now = (self.clock)();
                    for id in &empty {
                        self.rest(*id, now + REST_AFTER_EMPTY);
                    }
                    missed.extend(empty.into_iter().map(|id| (id, "found nothing".to_owned())));
                    return Ok(SearchAnswer { source: Some(id), results, missed });
                }
                Err(error) => {
                    self.rest(id, (self.clock)() + rest_after(&error));
                    missed.push((id, in_short(&error)));
                }
            }
        }
        if empty.is_empty() {
            return Err(WebError::NoSearchAnswer(
                missed.iter().map(|(id, why)| format!("{} {why}", id.title())).collect::<Vec<_>>().join(", "),
            ));
        }
        Ok(SearchAnswer { source: None, results: Vec::new(), missed })
    }

    fn rest(&self, id: SourceId, until: Instant) {
        self.rests.lock().insert(id, Rest { address: self.addresses.get(&id).copied(), until });
    }

    /// The sources that do not rest. When all of them do, the one that is due first.
    fn awake(&self, now: Instant) -> Vec<&dyn SearchSource> {
        let resting = |s: &&Box<dyn SearchSource>| {
            let id = s.id();
            self.rests.until(id, self.addresses.get(&id).copied(), now)
        };
        let awake: Vec<_> = self.sources.iter().filter(|s| resting(s).is_none()).map(|s| s.as_ref()).collect();
        if !awake.is_empty() {
            return awake;
        }
        self.sources.iter().min_by_key(resting).map(|s| s.as_ref()).into_iter().collect()
    }
}

/// The configured order: the preferred source, the owner's own, then the free ones.
fn order(config: &WebConfig) -> Vec<SourceId> {
    let choice = &config.search;
    let has = |id: SourceId| match id {
        SourceId::Searxng => !choice.searxng_url.is_empty(),
        SourceId::Firecrawl => config.firecrawl.is_some(),
        _ => choice.sources != SearchUse::Own,
    };
    if choice.sources == SearchUse::Off {
        return Vec::new();
    }
    let mut order: Vec<_> = SourceId::ALL.into_iter().filter(|id| has(*id)).collect();
    if let SearchUse::First(first) = choice.sources {
        order.sort_by_key(|id| *id != first);
    }
    order
}

fn in_short(error: &WebError) -> String {
    match error {
        WebError::Limited(why) => why.clone(),
        WebError::HttpStatus { status, .. } => format!("answered with HTTP {status}"),
        WebError::Transport(_) | WebError::ResolveFailed { .. } => "could not be reached".to_owned(),
        _ => "gave an answer Eva could not read".to_owned(),
    }
}

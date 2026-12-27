//! The search chain with fake services: order, failover, rests, limits and the owner's choice.
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eva_harness::{ToolContext, Workspace};
use eva_webtools::search::{Rests, SEARCH_FILE};
use eva_webtools::{
    FirecrawlConfig, HostResolver, HttpRequest, HttpResponse, HttpTransport, PageCache, SearchAsk, SearchChain,
    SearchChoice, SearchResult, SearchSource, SearchUse, SourceId, WebConfig, WebError,
};
use serde_json::json;

const DDG: &str = "html.duckduckgo.com";
const PARALLEL: &str = "search.parallel.ai";
const KEENABLE: &str = "api.keenable.ai";
const EXA: &str = "mcp.exa.ai";

fn duckduckgo_page() -> String {
    let hit = |url: &str, title: &str, text: &str| {
        format!(
            "<h2 class=\"result__title\"><a rel=\"nofollow\" class=\"result__a\" href=\"//duckduckgo.com/l/?uddg={url}&amp;rut=1\">{title}</a></h2>\
             <a class=\"result__url\" href=\"//duckduckgo.com/l/?uddg={url}&amp;rut=1\">shown address</a>\
             <a class=\"result__snippet\" href=\"//duckduckgo.com/l/?uddg={url}&amp;rut=1\">{text}</a>"
        )
    };
    format!(
        "<html><body><a class=\"result__a\" href=\"https://duckduckgo.com/y.js?ad_domain=shop.example\">An advertisement</a>\
         <a class=\"result__snippet\" href=\"https://duckduckgo.com/y.js?ad_domain=shop.example\">Buy now</a>{}{}</body></html>",
        hit("https%3A%2F%2Fexample.com%2Frust%3Fa%3D1%26b%3D2", "<b>Rust</b> &amp; Cargo", "All about\n <b>Rust</b>."),
        hit("https%3A%2F%2Fexample.org%2Fbook", "The book", "A book."),
    )
}

fn parallel_reply() -> String {
    let text = json!({"results":[{"url":"https://example.com/news","title":"News of the day","publish_date":"2026-12-20",
        "excerpts":["# News of the day\n\n...\n\nIt **snowed**."]}]})
    .to_string();
    json!({"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":text}],"isError":false}}).to_string()
}

fn exa_reply(text: &str, is_error: bool) -> String {
    let reply = json!({"result":{"content":[{"type":"text","text":text}],"isError":is_error},"jsonrpc":"2.0","id":1});
    format!("event: message\ndata: {reply}\n\n")
}

/// Answers per host and remembers every request.
#[derive(Default)]
struct Services {
    replies: Mutex<HashMap<String, Result<(u16, String), WebError>>>,
    asked: Mutex<Vec<HttpRequest>>,
}

impl Services {
    fn set(&self, host: &str, status: u16, body: impl Into<String>) {
        self.replies.lock().unwrap().insert(host.into(), Ok((status, body.into())));
    }
    fn hosts(&self) -> Vec<String> {
        let host = |r: &HttpRequest| url::Url::parse(&r.url).unwrap().host_str().unwrap().to_owned();
        self.asked.lock().unwrap().drain(..).map(|r| host(&r)).collect()
    }
}

impl HttpTransport for Services {
    fn send(&self, request: HttpRequest) -> Result<HttpResponse, WebError> {
        let host = url::Url::parse(&request.url).unwrap().host_str().unwrap().to_owned();
        self.asked.lock().unwrap().push(request);
        let reply = self.replies.lock().unwrap().get(&host).cloned();
        let (status, body) = reply.unwrap_or(Err(WebError::Transport("timed out".into())))?;
        Ok(HttpResponse { status, headers: Vec::new(), body: body.into_bytes() })
    }
}

struct Dns(IpAddr);
impl HostResolver for Dns {
    fn resolve(&self, _host: &str, port: u16) -> Result<Vec<SocketAddr>, WebError> {
        Ok(vec![SocketAddr::new(self.0, port)])
    }
}

fn chain(config: &WebConfig, services: &Arc<Services>) -> SearchChain {
    let dns = Arc::new(Dns([93, 184, 216, 34].into()));
    SearchChain::with_network(config, dns, services.clone(), Arc::default()).expect("search is on")
}

fn find(chain: &SearchChain, query: &str) -> Result<eva_webtools::SearchAnswer, WebError> {
    chain.search(query, 5, false, &|| false)
}

#[test]
fn duckduckgo_answers_without_a_key_and_its_advertisements_are_left_out() {
    let services = Arc::new(Services::default());
    services.set(DDG, 200, duckduckgo_page());
    let chain = chain(&WebConfig::default(), &services);
    let answer = chain.search("rust & cargo", 5, true, &|| false).unwrap();
    assert_eq!(answer.source, Some(SourceId::DuckDuckGo));
    let shown: Vec<_> = answer.results.iter().map(|r| (r.title.as_str(), r.url.as_str(), r.summary.as_str())).collect();
    assert_eq!(
        shown,
        [
            ("Rust & Cargo", "https://example.com/rust?a=1&b=2", "All about Rust."),
            ("The book", "https://example.org/book", "A book.")
        ]
    );
    let asked = services.asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].url, "https://html.duckduckgo.com/html/?q=rust+%26+cargo&df=w");
    assert!(asked[0].resolved_addrs.is_some(), "the checked address is the one that is used");
    let agent = asked[0].headers.iter().find(|(k, _)| k == "User-Agent").unwrap();
    assert_eq!(agent.1, "eva-webtools/0.1", "Eva never pretends to be a browser");
}

#[test]
fn a_robot_check_a_limit_and_a_timeout_move_on_in_the_same_call_and_rest() {
    let services = Arc::new(Services::default());
    services.set(DDG, 202, "<form id=\"challenge-form\"></form>");
    services.set(KEENABLE, 429, "{}");
    let text = "Title: A page\nURL: https://example.com/a\nPublished: 2026-12-19T10:00:00.000Z\nAuthor: N/A\nHighlights:\n1.\n\n...\n\nGood words.\n\n---\n\nTitle: No address\n";
    services.set(EXA, 200, exa_reply(text, false));
    let chain = chain(&WebConfig::default(), &services);
    let answer = find(&chain, "demo").unwrap();
    assert_eq!(answer.source, Some(SourceId::Exa));
    assert_eq!(answer.results, [SearchResult {
        title: "A page".into(),
        url: "https://example.com/a".into(),
        summary: "Good words.".into(),
        date: Some("2026-12-19".into()),
    }]);
    assert_eq!(services.hosts(), [DDG, PARALLEL, KEENABLE, EXA]);
    let why: Vec<_> = answer.missed.iter().map(|(id, why)| format!("{} {why}", id.title())).collect();
    assert_eq!(why, [
        "DuckDuckGo does not answer Eva right now (HTTP 202)",
        "Parallel could not be reached",
        "Keenable answered with HTTP 429"
    ]);
    // The next question goes straight to the source that works.
    find(&chain, "again").unwrap();
    assert_eq!(services.hosts(), [EXA]);
}

#[test]
fn a_robot_check_on_an_ordinary_answer_is_recognised_and_a_limit_told_as_a_tool_error_too() {
    let services = Arc::new(Services::default());
    services.set(DDG, 200, "<div class=\"anomaly-modal__title\">Unfortunately, bots use DuckDuckGo too.</div>");
    services.set(EXA, 200, exa_reply("You have hit the free limit", true));
    let error = find(&chain(&WebConfig::default(), &services), "demo").unwrap_err();
    let said = error.to_string();
    assert!(said.contains("DuckDuckGo asked for a robot check"), "{said}");
    assert!(said.contains("Exa is at its limit for free searches"), "{said}");
    assert!(said.contains("try again in a few minutes"), "{said}");
}

/// A source that does what the test says, with a clock the test moves.
struct Scripted(SourceId, Arc<Mutex<Result<usize, WebError>>>, Arc<Mutex<Vec<SourceId>>>);
impl SearchSource for Scripted {
    fn id(&self) -> SourceId {
        self.0
    }
    fn search(&self, ask: &SearchAsk<'_>) -> Result<Vec<SearchResult>, WebError> {
        assert!(ask.timeout <= Duration::from_secs(25));
        self.2.lock().unwrap().push(self.0);
        let hit = SearchResult { title: "t".into(), url: "https://example.com".into(), ..Default::default() };
        self.1.lock().unwrap().clone().map(|n| vec![hit; n])
    }
}

#[test]
fn a_resting_source_comes_back_and_when_all_rest_the_first_one_due_is_asked() {
    let now = Arc::new(Mutex::new(Instant::now()));
    let clock = Arc::clone(&now);
    let log = Arc::new(Mutex::new(Vec::new()));
    let limited = || Err(WebError::Limited("is at its limit".into()));
    let (first, second) = (Arc::new(Mutex::new(limited())), Arc::new(Mutex::new(Ok(1))));
    let chain = SearchChain::new(
        vec![
            Box::new(Scripted(SourceId::DuckDuckGo, first.clone(), log.clone())),
            Box::new(Scripted(SourceId::Parallel, second.clone(), log.clone())),
        ],
        Arc::new(Rests::default()),
        Arc::new(move || *clock.lock().unwrap()),
    );
    let asked = || std::mem::take(&mut *log.lock().unwrap());
    use SourceId::{DuckDuckGo as One, Parallel as Two};
    find(&chain, "q").unwrap();
    assert_eq!(asked(), [One, Two]);
    find(&chain, "q").unwrap();
    assert_eq!(asked(), [Two], "a limited source rests");
    *second.lock().unwrap() = Err(WebError::Transport("timed out".into()));
    assert!(find(&chain, "q").is_err());
    assert_eq!(asked(), [Two]);
    assert!(find(&chain, "q").is_err());
    assert_eq!(asked(), [Two], "both rest, the slow one is due first");
    *now.lock().unwrap() += Duration::from_secs(601);
    *first.lock().unwrap() = Ok(0);
    *second.lock().unwrap() = Ok(1);
    let answer = find(&chain, "q").unwrap();
    assert_eq!((asked(), answer.source), (vec![One, Two], Some(Two)));
    assert_eq!(answer.missed, [(One, "found nothing".to_owned())]);
    find(&chain, "q").unwrap();
    assert_eq!(asked(), [Two], "the empty one rests for a minute");
    *now.lock().unwrap() += Duration::from_secs(61);
    *second.lock().unwrap() = Ok(0);
    // Nobody knows anything: that is an answer, and nobody is punished for it.
    for _ in 0..2 {
        let answer = find(&chain, "q").unwrap();
        assert_eq!((answer.source, answer.results.len(), asked()), (None, 0, vec![One, Two]));
    }
    assert!(chain.search("q", 5, false, &|| true).is_err(), "a stopped turn asks nobody");
    assert!(asked().is_empty());
}

#[test]
fn the_owners_service_comes_first_and_the_choice_changes_the_order() {
    let own = WebConfig::default().with_firecrawl(FirecrawlConfig::new("https://reader.example.com"));
    let choose = |sources: SearchUse, searxng: &str| {
        let choice = SearchChoice::new(sources, searxng).unwrap();
        SearchChain::from_config(&own.clone().with_search(choice)).map(|c| c.sources()).unwrap_or_default()
    };
    use SourceId::*;
    assert_eq!(choose(SearchUse::Auto, ""), [Firecrawl, DuckDuckGo, Parallel, Keenable, Exa]);
    assert_eq!(choose(SearchUse::Auto, "http://127.0.0.1:8080/"), [Searxng, Firecrawl, DuckDuckGo, Parallel, Keenable, Exa]);
    assert_eq!(choose(SearchUse::First(Keenable), ""), [Keenable, Firecrawl, DuckDuckGo, Parallel, Exa]);
    assert_eq!(choose(SearchUse::Own, ""), [Firecrawl]);
    assert!(choose(SearchUse::Off, "http://127.0.0.1:8080").is_empty());
    let nothing_own = WebConfig::default().with_search(SearchChoice::new(SearchUse::Own, "").unwrap());
    assert!(SearchChain::from_config(&nothing_own).is_none());
}

#[test]
fn searxng_is_asked_for_json_and_a_refusal_says_what_to_change() {
    let services = Arc::new(Services::default());
    let config = WebConfig::default().with_search(SearchChoice::new(SearchUse::Own, "http://192.0.2.10:8080/find/").unwrap());
    services.set("192.0.2.10", 200, json!({"results":[{"url":"https://example.com/x","title":"X","content":"words","publishedDate":"2026-12-18T00:00:00"}]}).to_string());
    let chain = chain(&config, &services);
    let answer = chain.search("demo", 5, true, &|| false).unwrap();
    assert_eq!((answer.source, answer.results[0].date.as_deref()), (Some(SourceId::Searxng), Some("2026-12-18")));
    assert_eq!(services.asked.lock().unwrap()[0].url, "http://192.0.2.10:8080/find/search?q=demo&format=json&time_range=week");
    services.set("192.0.2.10", 403, "");
    let said = find(&chain, "demo").unwrap_err().to_string();
    assert!(said.contains("search.formats"), "{said}");
}

#[test]
fn a_corrected_service_address_is_tried_without_resetting_other_sources() {
    let services = Arc::new(Services::default());
    let rests = Arc::new(Rests::default());
    let ask = |search: &str, reader: &str| {
        let config = WebConfig::default()
            .with_search(SearchChoice::new(SearchUse::Auto, search).unwrap())
            .with_firecrawl(FirecrawlConfig::new(reader));
        let dns = Arc::new(Dns([93, 184, 216, 34].into()));
        let chain = SearchChain::with_network(&config, dns, services.clone(), rests.clone()).unwrap();
        find(&chain, "demo").unwrap();
        services.hosts()
    };
    let search = "http://192.0.2.10:8080";
    let reader = "http://192.0.2.11:3002";
    services.set("192.0.2.10", 403, "");
    services.set("192.0.2.11", 429, "");
    services.set(DDG, 429, "");
    services.set(PARALLEL, 200, parallel_reply());
    assert_eq!(ask(search, reader), ["192.0.2.10", "192.0.2.11", DDG, PARALLEL]);
    assert_eq!(ask(search, reader), [PARALLEL]);

    // Same host, different path. Other services still rest, including the public one.
    let corrected = "http://192.0.2.10:8080/find";
    services.set("192.0.2.10", 200, r#"{"results":[{"url":"https://example.com/result"}]}"#);
    assert_eq!(ask(corrected, reader), ["192.0.2.10"]);
    assert_eq!(ask(search, "http://192.0.2.11:3003"), ["192.0.2.11", PARALLEL]);
}

#[test]
fn a_free_source_whose_name_points_into_the_home_network_is_not_contacted() {
    let services = Arc::new(Services::default());
    services.set(DDG, 200, duckduckgo_page());
    let dns = Arc::new(Dns([192, 168, 1, 5].into()));
    let chain = SearchChain::with_network(&WebConfig::default(), dns, services.clone(), Arc::default()).unwrap();
    assert!(find(&chain, "demo").is_err());
    assert!(services.asked.lock().unwrap().is_empty());
}

#[test]
fn the_tool_says_who_answered_and_marks_the_results_as_untrusted() {
    let services = Arc::new(Services::default());
    services.set(DDG, 403, "");
    services.set(PARALLEL, 200, parallel_reply());
    struct NoReader;
    impl eva_webtools::WebBackend for NoReader {
        fn read_page(&self, _: &str) -> Result<eva_webtools::PageContent, WebError> {
            unreachable!()
        }
    }
    let cache = Arc::new(PageCache::new(Duration::from_secs(1), 1));
    let tools = eva_webtools::build_tools_with(Arc::new(NoReader), cache, 10, Some(chain(&WebConfig::default(), &services)));
    let dir = tempfile_dir();
    let (ws, cancel) = (Workspace::new(&dir).unwrap(), AtomicBool::new(false));
    let out = tools[1].run(json!({"query":"news","recent":true}), &ToolContext::new(&ws, &cancel));
    assert!(!out.is_error);
    assert!(out.content.starts_with(eva_webtools::UNTRUSTED_DATA_NOTICE));
    let expected = "Source: Parallel\n(DuckDuckGo does not answer Eva right now (HTTP 403).)\n1. News of the day\n   URL: https://example.com/news\n   Date: 2026-12-20\n   News of the day It snowed.";
    assert!(out.content.contains(expected), "{}", out.content);
    assert_eq!(out.summary, "1 web result(s) for \"news\" from Parallel");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_choice_is_kept_in_one_file_and_a_damaged_file_keeps_search_off() {
    let dir = tempfile_dir();
    assert_eq!(SearchChoice::load(&dir), SearchChoice::default());
    let choice = SearchChoice::new(SearchUse::parse(" DuckDuckGo ").unwrap(), "http://127.0.0.1:8080/").unwrap();
    choice.save(&dir).unwrap();
    assert_eq!(SearchChoice::load(&dir), choice);
    assert_eq!(choice.searxng_url, "http://127.0.0.1:8080");
    for bad in ["{", "{\"sources\":\"nothing\"}", "{\"sources\":\"searxng\"}"] {
        std::fs::write(dir.join(SEARCH_FILE), bad).unwrap();
        assert_eq!(SearchChoice::load(&dir).sources, SearchUse::Off, "{bad}");
    }
    assert!(SearchUse::parse("bing").unwrap_err().contains("duckduckgo"));
    for bad in ["file:///etc", "http://me:pass@192.0.2.10", "192.0.2.10:8080", "http://192.0.2.10/?q=1"] {
        assert!(SearchChoice::new(SearchUse::Auto, bad).is_err(), "{bad}");
    }
    assert!(SearchChoice::new(SearchUse::First(SourceId::Searxng), "").is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

fn tempfile_dir() -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("eva-search-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

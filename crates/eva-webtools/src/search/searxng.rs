//! The owner's own SearXNG, asked for JSON.

use serde::Deserialize;

use super::free::Net;
use super::{SearchAsk, SearchResult, SearchSource, SourceId};
use crate::error::WebError;
use crate::safety::validate_service_url;

pub struct Searxng {
    address: String,
    net: Net,
}

impl Searxng {
    pub fn new(address: &str, net: Net) -> Self {
        Self { address: address.to_owned(), net }
    }
}

#[derive(Deserialize)]
struct Reply {
    results: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    #[serde(default)]
    url: String,
    #[serde(default)]
    title: String,
    content: Option<String>,
    #[serde(rename = "publishedDate")]
    published: Option<String>,
}

impl SearchSource for Searxng {
    fn id(&self) -> SourceId {
        SourceId::Searxng
    }

    fn search(&self, ask: &SearchAsk<'_>) -> Result<Vec<SearchResult>, WebError> {
        // The owner typed this address, so it may be on this computer or the home network.
        let base = validate_service_url(&self.address)?;
        let mut url = base.clone();
        let path = base.path().trim_end_matches('/');
        url.set_path(&if path.ends_with("/search") { path.to_owned() } else { format!("{path}/search") });
        url.query_pairs_mut().append_pair("q", ask.query).append_pair("format", "json");
        if ask.recent {
            url.query_pairs_mut().append_pair("time_range", "week");
        }
        let response = self.net.get_own(url, ask.timeout)?;
        if response.status == 403 {
            return Err(WebError::Limited("does not allow JSON answers (add json to search.formats in its settings)".into()));
        }
        let reply: Reply = Net::json(&response)?;
        let tidy = |h: Hit| SearchResult::tidy(&h.title, &h.url, h.content.as_deref().unwrap_or(""), h.published.as_deref());
        Ok(reply.results.into_iter().filter_map(tidy).take(ask.limit).collect())
    }
}

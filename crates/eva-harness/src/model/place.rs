//! What a server nearby does with a request before its first word. A server of the person's own
//! often has one place only, and a request can wait there for minutes behind another one.
//!
//! llama.cpp tells it: `/slots` shows its places, and `return_progress` makes it say when it begins
//! to read. No other server is asked for more than one look at `/slots`, and no service at all.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::queue;

/// What a person can be told while a model has not said a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerNews {
    /// Other requests take every place of the server.
    Busy,
    /// Requests of Eva take every place of the server, and this one waits in Eva for its turn. The
    /// next news is [`ServerNews::Reading`], as soon as the server has it.
    Queued,
    /// Nothing came for a while, and the server does not say why.
    Silent,
    /// The server reads this request.
    Reading,
    /// The first piece of the reply is here. Follows only after one of the others.
    Answers,
}

/// A quick server gets no look at its places.
pub(super) const LOOK_AFTER: Duration = Duration::from_secs(1);
const LOOK_AGAIN: Duration = Duration::from_secs(2);
/// Reading that is over sooner would only be a word that comes and goes.
const A_WHILE: Duration = Duration::from_secs(2);
const SILENT_AFTER: Duration = Duration::from_secs(10);

/// Who takes the places of the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Places {
    /// All of them are taken by others.
    Others,
    /// One is free, so this request has its own.
    Free,
    /// All are taken, and this request may be one of those.
    Unclear,
}

/// Where a server shows its places.
#[derive(Default)]
pub(super) struct Slots {
    pub url: String,
    /// The key that goes with requests to this server.
    pub api_key: Option<String>,
    /// The server itself and the model, for [`queue::set_places`].
    pub server: String,
    pub model: String,
}

/// Follows one request until its first word.
pub(super) struct Watch<'a> {
    tell: &'a (dyn Fn(ServerNews) + Send + Sync),
    server: Option<Slots>,
    looks: Option<(Receiver<Places>, Sender<()>)>,
    /// The server says when it begins to read. Until then no place is this request's.
    says_when: bool,
    since: Instant,
    places: Option<Places>,
    begun: bool,
    told: Option<ServerNews>,
}

impl<'a> Watch<'a> {
    pub(super) fn new(server: Slots, says_when: bool, told: Option<ServerNews>, tell: &'a (dyn Fn(ServerNews) + Send + Sync)) -> Self {
        Self { tell, server: Some(server), looks: None, says_when, since: Instant::now(), places: None, begun: false, told }
    }

    /// The server began with this request.
    pub(super) fn begun(&mut self) {
        self.begun = true;
        self.looks = None;
        self.server = None;
        // The next token can arrive before another timeout. If the person
        // was already waiting, report the transition on the first frame.
        if self.told.is_some() {
            self.notify(self.since.elapsed());
        }
    }

    /// Nothing came for a moment.
    pub(super) fn waits(&mut self) {
        let waited = self.since.elapsed();
        if waited >= LOOK_AFTER {
            if let Some(server) = self.server.take() {
                self.looks = Some(look(server, self.says_when));
            }
        }
        if let Some(places) = self.looks.as_ref().and_then(|(looks, _)| looks.try_iter().last()) {
            self.places = Some(places);
        }
        self.notify(waited);
    }

    fn notify(&mut self, waited: Duration) {
        if let Some(news) = self.news(waited).filter(|news| self.told != Some(*news)) {
            self.told = Some(news);
            (self.tell)(news);
        }
    }

    fn news(&self, waited: Duration) -> Option<ServerNews> {
        let reads = (self.told.is_some() || waited >= A_WHILE).then_some(ServerNews::Reading);
        match self.places {
            _ if self.begun => reads,
            Some(Places::Others) => Some(ServerNews::Busy),
            Some(Places::Free) => reads,
            // The place it waited for went to somebody, most likely to this request.
            Some(Places::Unclear) if self.told.is_some_and(|news| news != ServerNews::Silent) => reads,
            _ => (waited >= SILENT_AFTER).then_some(ServerNews::Silent),
        }
    }

    /// The first piece of the reply is here.
    pub(super) fn answers(self) {
        if self.told.is_some() {
            (self.tell)(ServerNews::Answers);
        }
    }
}

/// Looks at the places now and then, on a thread of its own because a busy server is slow to say
/// it. Ends when the server does not tell, or when the caller drops its end.
fn look(server: Slots, says_when: bool) -> (Receiver<Places>, Sender<()>) {
    let (found, looks) = mpsc::channel();
    let (here, gone) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let agent = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(10)).build();
        loop {
            let mut get = agent.get(&server.url);
            if let Some(key) = server.api_key.as_deref().filter(|key| !key.is_empty()) {
                get = get.set("Authorization", &format!("Bearer {key}"));
            }
            match super::sent(|| get.call()) {
                Ok(answer) => {
                    let list = answer.into_string().ok().and_then(|text| serde_json::from_str::<Value>(&text).ok());
                    let Some(places) = list.as_ref().and_then(|list| read(list, says_when)) else { return };
                    queue::set_places(&server.server, &server.model, list.as_ref().and_then(Value::as_array).map_or(1, Vec::len));
                    if found.send(places).is_err() {
                        return;
                    }
                }
                // It had no time for the question.
                Err(ureq::Error::Transport(_) | ureq::Error::Status(503, _)) => {}
                Err(ureq::Error::Status(..)) => return,
            }
            if gone.recv_timeout(LOOK_AGAIN) != Err(RecvTimeoutError::Timeout) {
                return;
            }
        }
    });
    (looks, here)
}

/// Reads the list of `/slots`. Nothing but who is at work is taken from it.
fn read(list: &Value, says_when: bool) -> Option<Places> {
    let slots = list.as_array().filter(|slots| !slots.is_empty())?;
    let works = slots.iter().map(|slot| slot["is_processing"].as_bool()).collect::<Option<Vec<bool>>>()?;
    if works.contains(&false) {
        return Some(Places::Free);
    }
    // A place that writes while nothing arrives here writes for somebody else.
    let writes = |slot: &Value| {
        let next = &slot["next_token"];
        let written = if next.is_array() { &next[0]["n_decoded"] } else { &next["n_decoded"] };
        written.as_u64().is_some_and(|tokens| tokens > 0)
    };
    Some(if says_when || slots.iter().all(writes) { Places::Others } else { Places::Unclear })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    #[test]
    fn a_place_belongs_to_somebody_else_only_when_that_is_sure() {
        let slot = |works: bool, written: u64| json!({"id": 0, "is_processing": works, "next_token": [{"n_decoded": written}]});
        let older = json!({"is_processing": true, "next_token": {"n_decoded": 7}});
        for (list, says_when, places) in [
            (json!([slot(true, 9)]), false, Some(Places::Others)),
            (json!([older]), false, Some(Places::Others)),
            // It reads: this request, or one before it. Only a server that says when it begins makes it sure.
            (json!([slot(true, 0)]), false, Some(Places::Unclear)),
            (json!([slot(true, 0)]), true, Some(Places::Others)),
            (json!([slot(true, 9), slot(true, 0)]), false, Some(Places::Unclear)),
            (json!([slot(true, 9), slot(false, 0)]), true, Some(Places::Free)),
            (json!([]), true, None),
            (json!([{"state": 1}]), true, None),
            (json!({"error": {"code": 501}}), true, None),
        ] {
            assert_eq!(read(&list, says_when), places, "{list}");
        }
    }

    #[test]
    fn a_busy_server_can_begin_and_answer_between_two_polls() {
        let told = Mutex::new(Vec::new());
        let tell = |news| told.lock().unwrap().push(news);
        let mut watch = Watch::new(Slots::default(), true, None, &tell);
        watch.places = Some(Places::Others);
        watch.waits();
        watch.begun();
        // Streaming servers can already have queued the first token.
        watch.answers();
        assert_eq!(*told.lock().unwrap(), [ServerNews::Busy, ServerNews::Reading, ServerNews::Answers]);

        told.lock().unwrap().clear();
        let mut quick = Watch::new(Slots::default(), true, None, &tell);
        quick.begun();
        quick.answers();
        assert!(told.lock().unwrap().is_empty());
    }

    #[test]
    fn news_come_once_and_never_claim_more_than_is_known() {
        let told = Mutex::new(Vec::new());
        let tell = |news| told.lock().unwrap().push(news);
        let watch = || Watch::new(Slots::default(), false, None, &tell);
        let at = Duration::from_secs;
        assert_eq!(watch().news(at(9)), None);
        assert_eq!(watch().news(at(10)), Some(ServerNews::Silent), "a server that tells nothing");
        assert_eq!(Watch { begun: true, ..watch() }.news(at(1)), None, "a short read is not worth a word");
        assert_eq!(Watch { begun: true, ..watch() }.news(at(2)), Some(ServerNews::Reading));
        assert_eq!(Watch { places: Some(Places::Others), ..watch() }.news(at(1)), Some(ServerNews::Busy));
        let after = |told, places| Watch { told: Some(told), places: Some(places), ..watch() }.news(at(20));
        assert_eq!(after(ServerNews::Busy, Places::Unclear), Some(ServerNews::Reading));
        assert_eq!(after(ServerNews::Silent, Places::Unclear), Some(ServerNews::Silent));
        assert_eq!(after(ServerNews::Reading, Places::Others), Some(ServerNews::Busy), "somebody else came first");

        watch().answers();
        let mut quick = Watch { begun: true, server: None, since: Instant::now() - at(3), ..watch() };
        quick.waits();
        quick.waits();
        quick.answers();
        assert_eq!(*told.lock().unwrap(), [ServerNews::Reading, ServerNews::Answers]);
    }
}

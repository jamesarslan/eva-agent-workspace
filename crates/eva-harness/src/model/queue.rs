//! The places of a model server nearby, shared by all conversations of this program.
//!
//! A server with 4 places works at 4 requests at a time, and each place still holds the text of
//! the conversation it had last. More requests would wait at the server, where their time runs
//! out, and one that gets a place there makes the server read a long conversation again. So Eva
//! sends as many requests as there are places. The others wait here, in order and for as long as
//! it takes. The place of a conversation that ran a short command stays free for a moment, so that
//! it is not read again from its beginning.
//!
//! No request names its place. llama.cpp gives a request the free place that holds most of its
//! beginning, which is the one it had. A request that names a place (`id_slot`) waits for that one
//! even when all others are free, and another program can be using it.
//!
//! A server with one place, and one that does not say how many it has, gets every request at once,
//! as if this file did not exist.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::service::host_and_port;
use crate::message::Message;

/// How long a place waits for its conversation to come back while others wait for a place.
const KEPT: Duration = Duration::from_secs(2);
/// Whoever waited this long gets the next place, also one that is kept for somebody.
const PATIENCE: Duration = Duration::from_secs(30);
/// How often a waiting request looks whether it was stopped.
const LOOK: Duration = Duration::from_millis(50);
/// More requests than this do not make the reading of one much slower: the server divides its
/// time, and hardly ever has more long texts to read at once.
const READ_AT_ONCE: usize = 8;

/// A server and a model on it.
type Name = (String, String);

static ALL: Mutex<BTreeMap<Name, Arc<Server>>> = Mutex::new(BTreeMap::new());

#[derive(Default)]
struct Server {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    places: usize,
    taken: usize,
    /// Every request currently at the server, also when the server has one place.
    in_flight: usize,
    /// Who waits, the first one in front, and since when.
    line: VecDeque<(u64, Instant)>,
    next_ticket: u64,
    /// Conversations that just left a place, and until when it is kept for them.
    kept: Vec<(u64, Instant)>,
}

fn server(address: &str, model: &str) -> Arc<Server> {
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(all.entry((origin(address), model.to_string())).or_default())
}

/// The server without the path, which a lane may write with or without `/v1`. This computer has
/// several names.
fn origin(address: &str) -> String {
    let (host, port) = host_and_port(address);
    let host = if matches!(host.as_str(), "127.0.0.1" | "[::1]") { "localhost" } else { &host };
    format!("{host}:{port}")
}

/// Remember that the server at `address` works at `places` requests for `model` at the same time.
pub fn set_places(address: &str, model: &str, places: usize) {
    let server = server(address, model);
    server.state().places = places;
    server.changed.notify_all();
}

/// How many requests the server at `address` works at the same time, as it said before. One when
/// it did not say.
pub fn places(address: &str) -> usize {
    let origin = origin(address);
    let all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    all.iter().filter(|((at, _), _)| *at == origin).map(|(_, server)| server.state().places).max().unwrap_or(1).max(1)
}

/// The requests of Eva at a server with several places.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Crowd {
    pub taken: usize,
    pub places: usize,
    /// Those that wait in Eva for a place.
    pub waiting: usize,
}

/// Who is at the server at `address` for `model` now. `None` when it has one place, when it did not
/// say how many it has, or when nobody is there.
pub fn crowd(address: &str, model: &str) -> Option<Crowd> {
    let server = {
        let all = ALL.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(all.get(&(origin(address), model.to_string()))?)
    };
    let state = server.state();
    let crowd = Crowd { taken: state.taken, places: state.places, waiting: state.line.len() };
    (crowd.places > 1 && crowd.taken > 0).then_some(crowd)
}

/// How many times longer the server at `address` may need for a long request, because it reads
/// others at the same time.
pub fn readers(address: &str) -> u32 {
    places(address).min(READ_AT_ONCE) as u32
}

/// What stays the same in every request of one conversation: the turn that asks, and how it
/// begins. Two chats can begin with the same words.
pub(super) fn conversation(turn: u64, messages: &[Message]) -> u64 {
    let mut hash = DefaultHasher::new();
    turn.hash(&mut hash);
    for message in messages.iter().take(2) {
        if let Message::System { content } | Message::User { content, .. } = message {
            content.as_str().hash(&mut hash);
        }
    }
    hash.finish()
}

/// A place at the server. It is free again when this is dropped.
pub(super) struct Place {
    server: Option<Arc<Server>>,
    tracked: Arc<Server>,
    conversation: u64,
    comes_back: bool,
}

impl Place {
    /// The conversation goes on after a tool, so its place is kept for a moment.
    pub(super) fn comes_back(&mut self) {
        self.comes_back = true;
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut state = self.tracked.state();
        state.in_flight = state.in_flight.saturating_sub(1);
        if self.server.is_some() {
            state.taken = state.taken.saturating_sub(1);
            if self.comes_back {
                state.kept.push((self.conversation, Instant::now() + KEPT));
            }
        }
        drop(state);
        self.tracked.changed.notify_all();
    }
}

#[cfg(test)]
/// Waits for a place at the server. `waits` hears how long it takes. `None` when it was stopped.
pub(super) fn enter(
    address: &str,
    model: &str,
    conversation: u64,
    cancel: &AtomicBool,
    waits: &mut dyn FnMut(Duration),
) -> Option<Place> {
    enter_with(address, model, conversation, false, cancel, waits)
}

/// Waits for a place at the server. When `wait_when_busy` is true, a server with one place waits
/// until nothing else is asked for before sending this side request. `None` when it was stopped.
pub(super) fn enter_with(
    address: &str,
    model: &str,
    conversation: u64,
    wait_when_busy: bool,
    cancel: &AtomicBool,
    waits: &mut dyn FnMut(Duration),
) -> Option<Place> {
    let server = server(address, model);
    let since = Instant::now();
    let mut state = server.state();
    let ticket = state.next_ticket;
    state.next_ticket += 1;
    state.line.push_back((ticket, since));
    loop {
        let now = Instant::now();
        if state.places < 2 {
            if !wait_when_busy || state.in_flight == 0 {
                state.leave_line(ticket);
                state.in_flight += 1;
                drop(state);
                return Some(Place { server: None, tracked: server, conversation, comes_back: false });
            }
        } else if state.lets_in(ticket, conversation, now) {
            state.leave_line(ticket);
            state.taken += 1;
            state.in_flight += 1;
            drop(state);
            // The next one may find a place too.
            server.changed.notify_all();
            return Some(Place { server: Some(Arc::clone(&server)), tracked: server, conversation, comes_back: false });
        }
        state = server.changed.wait_timeout(state, LOOK).unwrap_or_else(|e| e.into_inner()).0;
        if cancel.load(Ordering::Relaxed) {
            state.leave_line(ticket);
            drop(state);
            server.changed.notify_all();
            return None;
        }
        // Whoever hears this may take its time, and nobody waits for that.
        drop(state);
        waits(since.elapsed());
        state = server.state();
    }
}

impl Server {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl State {
    fn leave_line(&mut self, ticket: u64) {
        self.line.retain(|(waiting, _)| *waiting != ticket);
    }

    /// Whether this one may go now. If so, the place that was kept for it is no longer kept.
    fn lets_in(&mut self, ticket: u64, conversation: u64, now: Instant) -> bool {
        self.kept.retain(|(_, until)| *until > now);
        let free = self.places.saturating_sub(self.taken);
        if free == 0 {
            return false;
        }
        if let Some(own) = self.kept.iter().position(|(kept, _)| *kept == conversation) {
            self.kept.remove(own);
            return true;
        }
        let Some((first, since)) = self.line.front().copied() else { return false };
        if first != ticket {
            return false;
        }
        if free > self.kept.len() {
            return true;
        }
        let waited_enough = now.saturating_duration_since(since) >= PATIENCE;
        if waited_enough {
            self.kept.remove(0);
        }
        waited_enough
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    static NEVER: AtomicBool = AtomicBool::new(false);

    fn enter_now(address: &str, conversation: u64) -> Place {
        enter(address, "coder", conversation, &NEVER, &mut |_| {}).expect("nobody stops it")
    }

    #[test]
    fn a_server_that_says_nothing_or_has_one_place_gets_everything_at_once() {
        for (address, said) in [("http://127.0.0.1:1", None), ("http://127.0.0.1:2", Some(1)), ("http://127.0.0.1:3", Some(0))] {
            if let Some(count) = said {
                set_places(address, "coder", count);
            }
            assert_eq!(places(address), 1, "{address}");
            let all: Vec<_> = (0..9).map(|n| enter_now(address, n)).collect();
            assert!(all.iter().all(|place| place.server.is_none()));
        }
    }

    #[test]
    fn the_address_counts_without_its_path_and_the_model_on_its_own() {
        set_places("http://127.0.0.1:4/v1", "coder", 4);
        assert_eq!(places("http://127.0.0.1:4"), 4);
        assert_eq!(places("http://127.0.0.1:4/v1/chat/completions"), 4);
        assert_eq!((places("http://localhost:4/v1"), places("http://[::1]:4"), places("http://gpu-box:4")), (4, 4, 1));
        assert_eq!(readers("http://127.0.0.1:4"), 4);
        assert!(enter("http://127.0.0.1:4", "other", 0, &NEVER, &mut |_| {}).unwrap().server.is_none());
        set_places("http://127.0.0.1:4/v1", "coder", 128);
        assert_eq!(readers("http://127.0.0.1:4"), 8);
    }

    #[test]
    fn as_many_go_in_as_there_are_places_and_the_others_follow_in_order() {
        let address = "http://127.0.0.1:5";
        set_places(address, "coder", 2);
        let (one, two) = (enter_now(address, 1), enter_now(address, 2));
        let (tx, rx) = mpsc::channel();
        std::thread::scope(|scope| {
            for n in 3..6 {
                let tx = tx.clone();
                scope.spawn(move || {
                    let place = enter_now(address, n);
                    tx.send(n).unwrap();
                    std::thread::sleep(Duration::from_millis(5));
                    drop(place);
                });
                // Each one is in the line before the next one comes.
                while server(address, "coder").state().line.len() < n as usize - 2 {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            std::thread::sleep(LOOK * 2);
            assert!(rx.try_recv().is_err(), "both places are taken");
            drop(one);
            assert_eq!([rx.recv().unwrap(), rx.recv().unwrap(), rx.recv().unwrap()], [3, 4, 5]);
            drop(two);
        });
        assert_eq!(server(address, "coder").state().taken, 0);
    }

    #[test]
    fn a_stopped_request_leaves_the_line() {
        let address = "http://127.0.0.1:6";
        set_places(address, "coder", 2);
        let places = [enter_now(address, 1), enter_now(address, 2)];
        let stop = AtomicBool::new(false);
        let mut heard = 0;
        let mut waits = |_| {
            heard += 1;
            stop.store(true, Ordering::Relaxed);
        };
        assert!(enter(address, "coder", 3, &stop, &mut waits).is_none());
        assert_eq!(heard, 1);
        assert!(server(address, "coder").state().line.is_empty());
        drop(places);
    }

    #[test]
    fn a_place_is_kept_for_a_moment_but_not_for_ever() {
        let now = Instant::now();
        let state = |waits_since: Instant| State {
            places: 2,
            taken: 1,
            in_flight: 1,
            line: [(7, waits_since)].into(),
            next_ticket: 8,
            kept: vec![(1, now + KEPT)],
        };
        assert!(!state(now).lets_in(7, 3, now), "the free place is kept for conversation 1");
        assert!(state(now).lets_in(9, 1, now), "which may go in before the others");
        assert!(state(now).lets_in(7, 3, now + KEPT), "it did not come back");
        assert!(state(now - PATIENCE).lets_in(7, 3, now), "it waited long enough");
        let mut two_free = State { taken: 0, ..state(now) };
        assert!(two_free.lets_in(7, 3, now) && two_free.kept.len() == 1, "another place is free");
        assert!(!State { taken: 2, ..state(now) }.lets_in(9, 1, now), "no place is free at all");
    }

    #[test]
    fn a_conversation_is_known_by_its_beginning() {
        let start = [Message::system("You are Eva."), Message::user("Fix it")];
        let longer = [&start[..], &[Message::user("And this")]].concat();
        let other = [Message::system("You are Eva."), Message::user("Read it")];
        assert_eq!(conversation(1, &start), conversation(1, &longer));
        assert_ne!(conversation(1, &start), conversation(1, &other));
        assert_ne!(conversation(1, &start), conversation(2, &start), "another chat with the same words");
    }

    #[test]
    fn a_side_request_waits_on_a_one_place_server_until_idle_or_stopped() {
        let address = "http://127.0.0.1:7";
        set_places(address, "coder", 1);
        let busy = enter_now(address, 1);
        let (tx, rx) = mpsc::channel();
        std::thread::scope(|scope| {
            let tx_wait = tx.clone();
            scope.spawn(move || {
                let place = enter_with(address, "coder", 2, true, &NEVER, &mut |_| {}).expect("waits until idle");
                tx_wait.send("entered").unwrap();
                drop(place);
            });
            let stop = AtomicBool::new(false);
            scope.spawn(move || {
                let mut tries = 0;
                let got = enter_with(address, "coder", 3, true, &stop, &mut |_| {
                    tries += 1;
                    stop.store(true, Ordering::Relaxed);
                });
                assert!(got.is_none() && tries >= 1);
                tx.send("cancelled").unwrap();
            });
            assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), "cancelled");
            std::thread::sleep(LOOK * 2);
            assert!(rx.try_recv().is_err(), "still waiting while the main request runs");
            drop(busy);
            assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), "entered");
        });
        assert_eq!(server(address, "coder").state().in_flight, 0);
    }
}

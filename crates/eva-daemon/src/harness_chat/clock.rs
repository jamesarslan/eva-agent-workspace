//! One time limit for the whole answer: how long a person waits while no model writes, thinks or
//! works. It runs on through retries and backup models, and stands still while a tool runs or
//! while Eva waits for the person or for a free place at the model server.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use eva_harness::ServerNews;
use eva_router::Lane;

const LIMIT: Duration = Duration::from_secs(eva_router::DEFAULT_SILENCE_TIMEOUT_SECS);

pub(super) const TIME_UP: &str =
    "No model answered in time, so Eva ended this turn. Send it again, or choose another model.";
pub(super) const WENT_QUIET: &str = "The model stopped writing for too long, so Eva ended this answer here.";

pub(super) struct Clock {
    limit: Duration,
    state: Mutex<Waiting>,
}

struct Waiting {
    since: Instant,
    /// Tools that run and questions that are open. More than one can be, one inside the other.
    paused: usize,
    /// Eva holds the request back until the server has a free place for it.
    queued: bool,
}

impl Clock {
    /// A lane with a longer time limit of its own keeps it, for example a large local model.
    pub fn for_lanes(lanes: &[Lane]) -> Self {
        let longest = lanes.iter().filter(|l| l.enabled).map(|l| l.limits.timeout_secs).max().unwrap_or(0);
        Self::new(LIMIT.max(Duration::from_secs(longest)))
    }

    fn new(limit: Duration) -> Self {
        Self { limit, state: Mutex::new(Waiting { since: Instant::now(), paused: 0, queued: false }) }
    }

    fn state(&self) -> MutexGuard<'_, Waiting> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A model wrote or thought something.
    pub fn heard(&self) {
        self.state().since = Instant::now();
    }

    pub fn pause(&self) {
        self.state().paused += 1;
    }

    pub fn go_on(&self) {
        let mut state = self.state();
        state.since = Instant::now();
        state.paused = state.paused.saturating_sub(1);
    }

    /// What a model server nearby does. The time before a request is sent is not the model's.
    pub fn server(&self, news: ServerNews) {
        let holds = news == ServerNews::Queued;
        if holds == std::mem::replace(&mut self.state().queued, holds) {
            return;
        }
        if holds { self.pause() } else { self.go_on() }
    }

    /// What is left for the models that come next.
    pub fn left(&self) -> Duration {
        let state = self.state();
        if state.paused > 0 { self.limit } else { self.limit.saturating_sub(state.since.elapsed()) }
    }

    pub fn ran_out(&self) -> bool {
        self.left().is_zero()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_silence_counts_and_waiting_for_a_person_does_not() {
        let clock = Clock::new(Duration::from_millis(20));
        let nap = || std::thread::sleep(Duration::from_millis(30));
        assert!(!clock.ran_out() && clock.left() <= Duration::from_millis(20));
        nap();
        assert!(clock.ran_out());
        clock.pause();
        assert!(!clock.ran_out(), "a tool runs or an approval is open");
        clock.go_on();
        assert!(!clock.ran_out(), "the time starts again afterwards");
        clock.go_on();
        nap();
        assert!(clock.ran_out(), "an extra end does not stop the clock");
    }

    #[test]
    fn waiting_for_a_place_at_the_server_does_not_count() {
        let clock = Clock::new(Duration::from_millis(400));
        let nap = || std::thread::sleep(Duration::from_millis(500));
        clock.server(ServerNews::Queued);
        clock.server(ServerNews::Queued);
        nap();
        assert!(!clock.ran_out(), "the request was not sent yet");
        clock.server(ServerNews::Reading);
        assert!(!clock.ran_out(), "the time starts again when it is sent");
        nap();
        assert!(clock.ran_out());
        clock.server(ServerNews::Busy);
        assert!(clock.ran_out(), "a server that is busy with others counts, as before");
    }

    #[test]
    fn default_chat_clock_allows_600s_silence_and_honors_longer_lane_override() {
        let make_lane = |timeout_secs| eva_router::Lane {
            id: "demo".into(),
            label: "Demo".into(),
            enabled: true,
            kind: eva_router::LaneKind::OpenAi {
                base_url: "http://127.0.0.1:8080/v1".into(),
                model: "demo-model".into(),
                api_key: String::new(),
                service: String::new(),
            },
            purposes: Vec::new(),
            limits: eva_router::LaneLimits {
                timeout_secs,
                ..Default::default()
            },
            read_only: false,
        };
        assert_eq!(Clock::for_lanes(&[]).limit, Duration::from_secs(600));
        assert_eq!(Clock::for_lanes(&[make_lane(0)]).limit, Duration::from_secs(600));
        assert_eq!(Clock::for_lanes(&[make_lane(900)]).limit, Duration::from_secs(900));
    }
}

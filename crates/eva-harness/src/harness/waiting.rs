//! What a turn says while its model is silent, and whether a call that failed gets another try.

use std::time::{Duration, Instant};

use super::MAX_TRANSIENT_RETRIES;
use crate::error::HarnessError;
use crate::event::HarnessEvent;
use crate::message::Message;
use crate::model::{current_stage, in_words, is_timeout_error, is_unreached, Stage};

/// Each of these tries can take as long as the time limit for a silent model.
const SILENT_RETRIES: usize = 1;
/// A server that restarts needs a quarter of a minute and more.
const AWAY_RETRIES: usize = 6;
/// Hard attempt cap for extended retries after work has begun (reaches 15 minutes at default base).
const EXTENDED_RETRIES: usize = 33;
/// No try waits longer than this many times the first one on a new prompt.
const LONGEST_STEP: u32 = 16;
/// Longest backoff step after work has begun (30 seconds at the default 500 ms base).
const EXTENDED_LONGEST_STEP: u32 = 60;
/// Total retry window after meaningful work has begun when no other model can take over.
const EXTENDED_BUDGET: Duration = Duration::from_secs(15 * 60);
/// Longest total wait (including `Retry-After`) on a first prompt with no ready alternative.
const PROMPT_BUDGET: Duration = Duration::from_secs(60);
/// Longest server-requested wait when another model waits or for errors outside the extended list.
const SHORT_ASKED_WAIT: Duration = Duration::from_secs(30);
const FIRST_WORD: Duration = Duration::from_secs(30);
const MINUTE: Duration = Duration::from_secs(60);

/// The sign of life for the person: after half a minute, and then once a minute.
pub(super) struct Waiting {
    begun: Instant,
    next: Duration,
}

impl Waiting {
    pub(super) fn new() -> Self {
        Self { begun: Instant::now(), next: FIRST_WORD }
    }

    /// The event that is due now, if any. The client asks about once a second.
    pub(super) fn due(&mut self) -> Option<HarnessEvent> {
        let waited = self.begun.elapsed();
        if waited < self.next {
            return None;
        }
        // Whole minutes, also after a stretch in which nobody asked.
        let now = if waited < MINUTE { FIRST_WORD } else { MINUTE * (waited.as_secs() / 60) as u32 };
        self.next = if now < MINUTE { MINUTE } else { now + MINUTE };
        let stage = current_stage();
        let what = match stage {
            Stage::Waits => "Still waiting for the model",
            Stage::Thinks => "Still thinking",
            Stage::Writes => "Still writing",
        };
        let message = format!("{what}, {}", in_words(now));
        Some(HarnessEvent::ModelWorking { seconds: now.as_secs(), begun: stage != Stage::Waits, message })
    }
}

// A system instruction (or an empty conversation) is still before any work.
fn first_prompt(last: Option<&Message>) -> bool {
    !matches!(last, Some(Message::Tool { .. } | Message::Assistant { .. }))
}

/// How many more tries a call gets after `err`. `last` is the newest message of the conversation.
pub(super) fn retries(err: &HarnessError, another_model_waits: bool, last: Option<&Message>, waited_for_loading: bool) -> usize {
    let is_new = first_prompt(last);
    // The next model answers sooner than this one. After the first step no other one can go on.
    let is_replaceable = another_model_waits && is_new;
    if is_replaceable && (is_away(err) || is_outage(err)) {
        return 0;
    }
    if is_extended(err, is_new) {
        return EXTENDED_RETRIES;
    }
    // A server that was never started looks like one without a network. The person should hear that
    // soon, as long as no work is lost by it.
    if is_away(err) {
        return AWAY_RETRIES;
    }
    if !is_timeout_error(err) {
        return MAX_TRANSIENT_RETRIES;
    }
    if is_replaceable {
        return 0;
    }
    // The client has asked a server that was loading its model once more itself.
    SILENT_RETRIES - usize::from(waited_for_loading)
}

/// Whether the server says that it cannot take the request now: it starts, or has too much to do.
fn is_away(err: &HarnessError) -> bool {
    matches!(err, HarnessError::ModelHttp { status: 429 | 502 | 503 | 520..=524 | 529, .. })
}

/// Whether the server could not be reached or closed the connection before answering.
fn is_outage(err: &HarnessError) -> bool {
    is_unreached(err) || matches!(err, HarnessError::ModelTransient { .. }) && !is_timeout_error(err)
}

/// Whether this failure qualifies for the 15-minute retry window after work has begun.
fn is_extended(err: &HarnessError, is_new: bool) -> bool {
    !is_new && (is_away(err) || is_outage(err))
}

/// The wait before try `attempt`. Nobody else can take over work that began, so a service that is
/// away for some seconds gets them.
pub(super) fn wait_before(attempt: usize, base: Duration, last: Option<&Message>) -> Duration {
    let (step, cap): (u32, u32) = if first_prompt(last) {
        (2, LONGEST_STEP)
    } else {
        (4, EXTENDED_LONGEST_STEP)
    };
    base.saturating_mul(step.saturating_pow(attempt as u32 - 1).min(cap))
}

/// The scheduled retry returned by [`RetryPlan::next_wait`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RetryDecision {
    pub(super) attempt: usize,
    pub(super) max_attempts: usize,
    pub(super) delay: Duration,
}

/// Clock-free retry state machine enforcing attempt caps and cumulative time budgets.
#[derive(Debug, Default)]
pub(super) struct RetryPlan {
    attempts: usize,
}

impl RetryPlan {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn attempts(&self) -> usize {
        self.attempts
    }

    /// Returns the next retry decision for `err`, or `None` when retries or time budget are spent.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn next_wait(
        &mut self,
        err: &HarnessError,
        another_model_waits: bool,
        last: Option<&Message>,
        waited_for_loading: bool,
        asked_wait: Option<Duration>,
        elapsed: Duration,
        base: Duration,
    ) -> Option<RetryDecision> {
        let is_new = first_prompt(last);
        let is_replaceable = another_model_waits && is_new;
        let max_attempts = retries(err, another_model_waits, last, waited_for_loading);
        if self.attempts >= max_attempts {
            return None;
        }
        let attempt = self.attempts + 1;
        let backoff = wait_before(attempt, base, last);
        let asked = asked_wait.unwrap_or_default();
        let budget = if is_extended(err, is_new) {
            Some(EXTENDED_BUDGET)
        } else if !is_replaceable && is_new && (is_away(err) || asked_wait.is_some()) {
            Some(PROMPT_BUDGET)
        } else {
            None
        };
        let delay = if let Some(budget) = budget {
            let remaining = budget.checked_sub(elapsed).filter(|time| !time.is_zero())?;
            if asked > remaining {
                return None;
            }
            backoff.min(remaining).max(asked)
        } else {
            if asked > SHORT_ASKED_WAIT {
                return None;
            }
            backoff.max(asked)
        };
        self.attempts = attempt;
        Some(RetryDecision { attempt, max_attempts, delay })
    }
}

/// Whole seconds remaining, rounded up so a live wait never reads "0 seconds".
fn ceil_secs(time: Duration) -> u64 {
    time.as_secs().saturating_add(u64::from(time.subsec_nanos() > 0))
}

/// A human-readable remaining wait: exact whole minutes, minutes+seconds, or seconds below two minutes.
pub(super) fn countdown_words(remaining: Duration) -> String {
    let secs = ceil_secs(remaining);
    if secs < 120 {
        return in_words(Duration::from_secs(secs));
    }
    let minutes = secs / 60;
    let rem = secs % 60;
    if rem == 0 {
        format!("{minutes} minutes")
    } else {
        format!("{minutes}m {rem:02}s")
    }
}

/// Next remaining-seconds mark strictly below `above`: every minute above 2m, every 15s down to 15s,
/// then 10s down to 1s.
fn next_countdown_mark(above: u64) -> Option<u64> {
    if above <= 1 {
        None
    } else if above > 120 {
        Some(((above - 1) / 60) * 60)
    } else if above > 15 {
        Some(((above - 1) / 15) * 15)
    } else if above > 10 {
        Some(10)
    } else {
        Some(above - 1)
    }
}

/// Clock-free live countdown emitted as transient `ModelWorking` events during a retry wait.
pub(super) struct RetryCountdown {
    total: Duration,
    next_at: Option<u64>,
}

impl RetryCountdown {
    pub(super) fn new(total: Duration) -> Self {
        Self { total, next_at: next_countdown_mark(ceil_secs(total)) }
    }

    /// Returns the countdown event due at `remaining`, if any.
    pub(super) fn due(&mut self, remaining: Duration) -> Option<HarnessEvent> {
        let target = self.next_at?;
        if remaining.is_zero() {
            self.next_at = None;
            return None;
        }
        let secs = ceil_secs(remaining);
        if secs > target {
            return None;
        }
        self.next_at = next_countdown_mark(secs);
        let elapsed = self.total.saturating_sub(remaining).as_secs();
        let message = format!("Retrying in {}…", countdown_words(Duration::from_secs(secs)));
        Some(HarnessEvent::ModelWorking { seconds: elapsed, begun: false, message })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_restarts_gets_longer_than_one_that_answers_with_an_error() {
        let http = |status| HarnessError::ModelHttp { status, body: String::new() };
        let no_network = HarnessError::ModelTransient { message: "failed to reach model server: Dns Failed".into() };
        let (asked, begun) = (Message::user("go"), Message::tool_result("1", "read_file", "text", false));
        let waits = |err: &HarnessError, another: bool, last: &Message| {
            let base = Duration::from_millis(500);
            let mut plan = RetryPlan::new();
            let mut elapsed = Duration::ZERO;
            while let Some(step) = plan.next_wait(err, another, Some(last), false, None, elapsed, base) {
                elapsed += step.delay;
                assert!(elapsed <= Duration::from_secs(900));
            }
            elapsed.as_millis()
        };
        for err in [http(429), http(502), http(503), http(520), http(521), http(522), http(523), http(524), http(529)] {
            assert_eq!((waits(&err, false, &asked), waits(&err, false, &begun)), (23_500, 900_000), "{err}");
            assert_eq!((waits(&err, true, &asked), waits(&err, true, &begun)), (0, 900_000), "{err}");
        }
        assert_eq!((waits(&no_network, false, &asked), waits(&no_network, false, &begun)), (3_500, 900_000));
        assert_eq!((waits(&no_network, true, &asked), waits(&no_network, true, &begun)), (0, 900_000));
        assert_eq!((waits(&http(500), false, &asked), waits(&http(500), false, &begun)), (3_500, 10_500));
    }

    #[test]
    fn a_person_hears_after_half_a_minute_and_then_every_minute() {
        let mut waiting = Waiting::new();
        let mut after = |seconds| {
            waiting.begun = Instant::now().checked_sub(Duration::from_secs(seconds)).unwrap();
            waiting.due().map(|event| match event {
                HarnessEvent::ModelWorking { seconds, begun: false, message } => (seconds, message),
                other => panic!("{other:?}"),
            })
        };
        assert_eq!(after(29), None);
        assert_eq!(after(31), Some((30, "Still waiting for the model, 30 seconds".into())));
        assert_eq!(after(45), None);
        assert_eq!(after(61), Some((60, "Still waiting for the model, 1 minute".into())));
        assert_eq!(after(119), None);
        assert_eq!(after(190), Some((180, "Still waiting for the model, 3 minutes".into())));
        assert_eq!(after(200), None);
        assert_eq!(after(240).unwrap().0, 240);
    }

    #[test]
    fn only_a_model_or_tool_step_can_begin_the_long_retry_window() {
        let busy = HarnessError::ModelHttp { status: 503, body: String::new() };
        let system = Message::system("Instructions");
        let prompt = Message::user("Start");
        let base = Duration::from_millis(500);
        for start in [None, Some(&system), Some(&prompt)] {
            assert_eq!(retries(&busy, true, start, false), 0);
            assert_eq!(retries(&busy, false, start, false), AWAY_RETRIES);
            assert_eq!(wait_before(2, base, start), Duration::from_secs(1));
            let mut plan = RetryPlan::new();
            assert!(plan.next_wait(&busy, false, start, false, Some(Duration::from_secs(61)), Duration::ZERO, base).is_none());
        }
    }

    #[test]
    fn extended_retry_plan_reaches_exact_900s_boundary_and_stops() {
        let err = HarnessError::ModelHttp { status: 503, body: String::new() };
        let begun = Message::tool_result("1", "write_file", "saved", false);
        let base = Duration::from_millis(500);

        // Default backoff accumulates to exact 900 s and then stops.
        let mut plan = RetryPlan::new();
        let mut elapsed = Duration::ZERO;
        let mut waits = Vec::new();
        while let Some(decision) = plan.next_wait(&err, false, Some(&begun), false, None, elapsed, base) {
            elapsed += decision.delay;
            waits.push(decision.delay);
        }
        assert_eq!(elapsed, EXTENDED_BUDGET);
        assert_eq!(waits.len(), EXTENDED_RETRIES);
        assert_eq!(waits[0], Duration::from_millis(500));
        assert_eq!(waits[1], Duration::from_secs(2));
        assert_eq!(waits[2], Duration::from_secs(8));
        assert_eq!(waits[3], Duration::from_secs(30));
        assert_eq!(*waits.last().unwrap(), Duration::from_millis(19_500));
        assert_eq!(plan.next_wait(&err, false, Some(&begun), false, None, EXTENDED_BUDGET, base), None);

        // Single Retry-After at exact 900 s is accepted; 901 s is rejected.
        let mut exact = RetryPlan::new();
        let d = exact
            .next_wait(&err, false, Some(&begun), false, Some(Duration::from_secs(900)), Duration::ZERO, base)
            .expect("900 s Retry-After fits exact budget");
        assert_eq!(d.delay, Duration::from_secs(900));
        assert_eq!(
            exact.next_wait(&err, false, Some(&begun), false, Some(Duration::ZERO), Duration::from_secs(900), base),
            None,
            "once 900 s elapsed, even Retry-After: 0 must stop"
        );
        let mut over = RetryPlan::new();
        assert_eq!(
            over.next_wait(&err, false, Some(&begun), false, Some(Duration::from_secs(901)), Duration::ZERO, base),
            None
        );

        // Multiple Retry-After responses summing to exact 900 s fit; summing to 901 s stops.
        let mut multi = RetryPlan::new();
        assert_eq!(
            multi
                .next_wait(&err, false, Some(&begun), false, Some(Duration::from_secs(500)), Duration::ZERO, base)
                .unwrap()
                .delay,
            Duration::from_secs(500)
        );
        assert_eq!(
            multi
                .next_wait(&err, false, Some(&begun), false, Some(Duration::from_secs(400)), Duration::from_secs(500), base)
                .unwrap()
                .delay,
            Duration::from_secs(400)
        );
        assert_eq!(
            multi.next_wait(&err, false, Some(&begun), false, Some(Duration::from_secs(1)), Duration::from_secs(900), base),
            None
        );

        // Near the boundary: 899 s elapsed accepts Retry-After: 1 s and rejects 2 s.
        let mut edge = RetryPlan::new();
        assert_eq!(
            edge.next_wait(&err, false, Some(&begun), false, Some(Duration::from_secs(2)), Duration::from_secs(899), base),
            None
        );
        assert_eq!(
            edge.next_wait(&err, false, Some(&begun), false, Some(Duration::from_secs(1)), Duration::from_secs(899), base)
                .unwrap()
                .delay,
            Duration::from_secs(1)
        );

        // Zero base delay still terminates at EXTENDED_RETRIES (never spins forever).
        let mut zero_base = RetryPlan::new();
        let mut count = 0;
        while zero_base
            .next_wait(&err, false, Some(&begun), false, None, Duration::ZERO, Duration::ZERO)
            .is_some()
        {
            count += 1;
        }
        assert_eq!(count, EXTENDED_RETRIES);
    }

    #[test]
    fn first_prompt_and_shorter_rules_keep_their_bounds() {
        let busy = HarnessError::ModelHttp { status: 429, body: String::new() };
        let server_err = HarnessError::ModelHttp { status: 500, body: String::new() };
        let timeout = HarnessError::ModelTransient {
            message: "the model server was reached but sent nothing at all for 3 minutes, so the request timed out".into(),
        };
        let asked = Message::user("go");
        let begun = Message::tool_result("1", "write_file", "saved", false);
        let base = Duration::from_millis(500);

        // First prompt without alternative honours cumulative Retry-After up to exact 60 s.
        let mut first = RetryPlan::new();
        assert_eq!(
            first
                .next_wait(&busy, false, Some(&asked), false, Some(Duration::from_secs(40)), Duration::ZERO, base)
                .unwrap()
                .delay,
            Duration::from_secs(40)
        );
        assert_eq!(
            first.next_wait(&busy, false, Some(&asked), false, Some(Duration::from_secs(21)), Duration::from_secs(40), base),
            None
        );
        assert_eq!(
            first
                .next_wait(&busy, false, Some(&asked), false, Some(Duration::from_secs(20)), Duration::from_secs(40), base)
                .unwrap()
                .delay,
            Duration::from_secs(20)
        );
        assert_eq!(
            first.next_wait(&busy, false, Some(&asked), false, None, Duration::from_secs(60), base),
            None
        );

        // Ready alternative at startup rejects 45 s Retry-After immediately.
        let mut alt = RetryPlan::new();
        assert_eq!(
            alt.next_wait(&busy, true, Some(&asked), false, Some(Duration::from_secs(45)), Duration::ZERO, base),
            None
        );

        // Errors outside the extended list keep shorter rules after begun work.
        let mut other = RetryPlan::new();
        let mut count = 0;
        while other
            .next_wait(&server_err, false, Some(&begun), false, None, Duration::ZERO, base)
            .is_some()
        {
            count += 1;
        }
        assert_eq!(count, MAX_TRANSIENT_RETRIES);

        // Silent timeouts get one retry (none once that retry is used, regardless of elapsed).
        let mut silent = RetryPlan::new();
        assert!(silent.next_wait(&timeout, false, Some(&begun), false, None, Duration::ZERO, base).is_some());
        assert!(silent.next_wait(&timeout, false, Some(&begun), false, None, Duration::from_secs(600), base).is_none());
    }

    #[test]
    fn retry_countdown_ticks_from_fifteen_minutes_down_to_one_second_and_never_zero() {
        let mut cd = RetryCountdown::new(EXTENDED_BUDGET);
        let mut ticks = Vec::new();
        for rem_secs in (0..=900).rev() {
            if let Some(HarnessEvent::ModelWorking { seconds, begun, message }) =
                cd.due(Duration::from_secs(rem_secs))
            {
                assert!(!begun);
                assert_eq!(seconds, 900 - rem_secs);
                ticks.push((rem_secs, message));
            }
        }
        assert_eq!(ticks.first().unwrap(), &(840, "Retrying in 14 minutes…".into()));
        assert!(ticks.contains(&(120, "Retrying in 2 minutes…".into())));
        assert!(ticks.contains(&(60, "Retrying in 1 minute…".into())));
        assert!(ticks.contains(&(15, "Retrying in 15 seconds…".into())));
        assert!(ticks.contains(&(10, "Retrying in 10 seconds…".into())));
        assert!(ticks.contains(&(2, "Retrying in 2 seconds…".into())));
        assert_eq!(ticks.last().unwrap(), &(1, "Retrying in 1 second…".into()));
        assert!(!ticks.iter().any(|(_, msg)| msg.starts_with("Retrying in 0 ")));

        // Near-zero fractional durations: 1500 ms ticks once at <= 1 s as "1 second", never "0 seconds".
        let mut near = RetryCountdown::new(Duration::from_millis(1_500));
        assert_eq!(near.due(Duration::from_millis(1_200)), None);
        let tick = near.due(Duration::from_millis(900)).expect("1 s tick");
        assert!(matches!(tick, HarnessEvent::ModelWorking { ref message, .. } if message == "Retrying in 1 second…"));
        assert_eq!(near.due(Duration::from_millis(1)), None);
        assert_eq!(near.due(Duration::ZERO), None);

        // Sub-second waits emit no countdown ticks.
        let mut sub = RetryCountdown::new(Duration::from_millis(500));
        assert_eq!(sub.due(Duration::from_millis(250)), None);
        assert_eq!(sub.due(Duration::from_millis(1)), None);
        assert_eq!(sub.due(Duration::ZERO), None);
    }

    #[test]
    fn silent_timeout_allows_only_one_retry_counting_loading_retry() {
        let silent_start = HarnessError::ModelTransient {
            message: "the model server was reached but sent nothing at all for 10 minutes, so the request timed out".into(),
        };
        let silent_mid = HarnessError::ModelCut(
            "the model server began to reply and then sent nothing for 10 minutes, so the request timed out".into(),
        );
        let asked = Message::user("go");
        let begun = Message::tool_result("1", "write_file", "saved", false);
        let base = Duration::from_millis(500);

        for err in [&silent_start, &silent_mid] {
            for last in [&asked, &begun] {
                assert_eq!(retries(err, false, Some(last), false), 1, "{err}");
                assert_eq!(retries(err, false, Some(last), true), 0, "{err}");

                let mut plan = RetryPlan::new();
                let first = plan
                    .next_wait(err, false, Some(last), false, None, Duration::ZERO, base)
                    .expect("one retry allowed after a silent timeout");
                assert_eq!((first.attempt, first.max_attempts), (1, 1));
                assert_eq!(
                    plan.next_wait(err, false, Some(last), false, None, Duration::from_secs(600), base),
                    None,
                    "no second retry after a silent timeout"
                );

                let mut after_loading = RetryPlan::new();
                assert_eq!(
                    after_loading.next_wait(err, false, Some(last), true, None, Duration::ZERO, base),
                    None,
                    "an internal loading retry already used the single silent retry"
                );
            }

            // Ready alternative at startup still hands off with 0 retries; begun work gets 1 (0 after loading).
            assert_eq!(retries(err, true, Some(&asked), false), 0, "{err}");
            assert_eq!(retries(err, true, Some(&asked), true), 0, "{err}");
            assert_eq!(retries(err, true, Some(&begun), false), 1, "{err}");
            assert_eq!(retries(err, true, Some(&begun), true), 0, "{err}");
        }
    }
}

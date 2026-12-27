//! A model that thinks for a while sends nothing that the page of a Work session could show. The
//! page then says that it thinks, so that it does not look as if nothing happened.

use std::time::{Duration, Instant};

use eva_harness::HarnessEvent;
use eva_turns::TurnEvent;

/// A shorter thought would only be a word that comes and goes.
const A_WHILE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Thinks {
    since: Option<Instant>,
    told: bool,
}

impl Thinks {
    /// The state the page hears of with this event: that the model has thought for a while, and
    /// later that this is over.
    pub(super) fn hears(&mut self, event: &TurnEvent, now: Instant) -> Option<&'static str> {
        if matches!(event, TurnEvent::Harness(HarnessEvent::ModelWorking { .. })) {
            // The page hears of it as "thinking", so the end has to follow.
            self.told = true;
            return None;
        }
        if !matches!(event, TurnEvent::Harness(HarnessEvent::ThinkingDelta { .. })) {
            return std::mem::take(self).told.then_some("thought");
        }
        let since = *self.since.get_or_insert(now);
        if self.told || now.duration_since(since) < A_WHILE {
            return None;
        }
        self.told = true;
        Some("thinking")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_thinking_is_told_once_and_its_end_too() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let thought = TurnEvent::Harness(HarnessEvent::ThinkingDelta { text: "hm".into() });
        let word = TurnEvent::Harness(HarnessEvent::TextDelta { text: "So".into() });
        let minute = TurnEvent::Harness(HarnessEvent::ModelWorking { seconds: 60, begun: true, message: "Still thinking, 1 minute".into() });

        let mut thinks = Thinks::default();
        for (event, ms, told) in [
            (&thought, 0, None),
            (&thought, 1_900, None),
            // A short thought is not told, and the next one is counted from its own start.
            (&word, 1_950, None),
            (&thought, 2_000, None),
            (&thought, 3_900, None),
            (&thought, 4_000, Some("thinking")),
            (&thought, 9_000, None),
            (&word, 9_100, Some("thought")),
            (&word, 9_200, None),
            // A model that shows no thoughts.
            (&minute, 70_000, None),
            (&minute, 130_000, None),
            (&word, 131_000, Some("thought")),
        ] {
            assert_eq!(thinks.hears(event, at(ms)), told, "{ms}");
        }
    }
}

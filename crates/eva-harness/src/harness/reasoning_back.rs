//! The model's own thinking while a turn runs, see `HarnessTuning::reasoning_back`.
//!
//! A model that thinks between its calls goes on better when it reads its earlier thoughts. The
//! client puts them back where the server wrote them. Here is decided which ones: only those of
//! the running turn, and not more than a part of the window. Thinking of finished turns is gone,
//! also where a model wrote it into its answer.

use std::borrow::Cow;
use std::sync::atomic::Ordering;

use super::thinking::strip_inline_thinking;
use super::Harness;
use crate::context::newest_user_message;
use crate::message::Message;
use crate::session::Session;

/// Thinking may take this part of the window.
const PART_OF_WINDOW: usize = 4;

/// The thinking of the next request.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Kept {
    /// How many of the newest replies keep theirs.
    pub(super) replies: usize,
    /// What it takes, before the estimate is corrected.
    pub(super) tokens: usize,
}

impl Harness {
    pub(super) fn kept_thinking(&self, session: &Session) -> Kept {
        if !self.config.tuning.reasoning_back {
            return Kept::default();
        }
        let sizes: Vec<usize> = replies_of_turn(session)
            .map(|message| match message {
                Message::Assistant { reasoning: Some(text), .. } => text.chars().count().div_ceil(4),
                _ => 0,
            })
            .collect();
        let limit = self.effective_budget(session).window_tokens / PART_OF_WINDOW;
        let kept = newest_within(&sizes, limit);
        // Until the server has shown thinking, or when it refused it, none is sent.
        let sent = self.server_takes_thinking.load(Ordering::Relaxed) && !session.estimator().counts_thinking();
        Kept { tokens: if sent { kept.tokens } else { 0 }, ..kept }
    }

    /// The same in tokens as this server counts them.
    pub(super) fn thinking_tokens(&self, session: &Session) -> usize {
        (self.kept_thinking(session).tokens as f64 * session.estimator().factor()).ceil() as usize
    }
}

/// The replies of the running turn that a request still holds.
fn replies_of_turn(session: &Session) -> impl DoubleEndedIterator<Item = &Message> {
    let messages = session.messages();
    let summarized = session.latest_summary().map_or(0, |s| s.covers_through_message);
    let start = newest_user_message(messages).map_or(0, |at| at + 1).max(summarized).min(messages.len());
    messages[start..].iter().filter(|m| matches!(m, Message::Assistant { .. }))
}

/// The newest replies whose thinking stays within `limit`. When it gets too much, the older half
/// goes at once, so that the beginning of the request then stays the same for some steps.
fn newest_within(sizes: &[usize], limit: usize) -> Kept {
    let (mut first, mut tokens) = (0, 0);
    for (at, size) in sizes.iter().enumerate() {
        tokens += size;
        if tokens > limit {
            while first <= at && tokens > limit / 2 {
                tokens -= sizes[first];
                first += 1;
            }
        }
    }
    Kept { replies: sizes.len() - first, tokens }
}

/// The request without the thinking that a model wrote into the replies of finished turns.
pub(super) fn without_old_thinking<'a>(session: &Session, request: Cow<'a, [Message]>) -> Cow<'a, [Message]> {
    let of_turn = replies_of_turn(session).count();
    let replies = request.iter().filter(|m| matches!(m, Message::Assistant { .. })).count();
    let mut shorter = None;
    let finished = request.iter().enumerate().filter_map(|(at, message)| match message {
        Message::Assistant { content, .. } => Some((at, content)),
        _ => None,
    });
    for (at, content) in finished.take(replies.saturating_sub(of_turn)) {
        let answer = strip_inline_thinking(content);
        if answer != *content {
            if let Message::Assistant { content, .. } = &mut shorter.get_or_insert_with(|| request.to_vec())[at] {
                *content = answer.trim_start().into();
            }
        }
    }
    shorter.map_or(request, Cow::Owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::HarnessConfig;
    use crate::tuning::HarnessTuning;
    use crate::workspace::Workspace;

    #[test]
    fn the_newest_thinking_stays_and_the_older_half_goes_at_once() {
        let kept = |sizes: &[usize]| {
            let kept = newest_within(sizes, 100);
            (kept.replies, kept.tokens)
        };
        assert_eq!(kept(&[]), (0, 0));
        assert_eq!(kept(&[40, 0, 60]), (3, 100));
        assert_eq!(kept(&[40, 0, 60, 1]), (1, 1));
        assert_eq!(kept(&[20; 5]), (5, 100));
        assert_eq!(kept(&[20; 6]), (2, 40));
        // The start does not move again until the limit is reached once more.
        assert_eq!(kept(&[20; 9]), (5, 100));
        assert_eq!(kept(&[20; 10]), (2, 40));
        assert_eq!(kept(&[10, 500]), (0, 0));
        assert_eq!(kept(&[10, 500, 30]), (1, 30));
    }

    #[test]
    fn only_replies_of_this_turn_that_no_summary_replaced_keep_their_thinking() {
        let dir = std::env::temp_dir().join(format!("eva-kept-thinking-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut session = Session::create(&dir, "s1").unwrap();
        let reply = |thought: &str| Message::assistant("", Some(thought.into()), Vec::new());
        for message in [Message::user("One"), reply("old"), Message::user("Two"), reply("abcd"), reply("abcdefgh"), reply("ab")] {
            session.append_message(message).unwrap();
        }
        let harness = |on| {
            let tuning = HarnessTuning { reasoning_back: on, ..HarnessTuning::default() };
            Harness::new(Workspace::new(&dir).unwrap(), HarnessConfig { tuning, ..HarnessConfig::default() })
        };
        assert_eq!(harness(false).kept_thinking(&session), Kept::default());
        let harness = harness(true);
        // Nothing is counted before the server has shown that it takes thinking.
        assert_eq!(harness.kept_thinking(&session), Kept { replies: 3, tokens: 0 });
        harness.server_takes_thinking.store(true, Ordering::Relaxed);
        assert_eq!(harness.kept_thinking(&session), Kept { replies: 3, tokens: 1 + 2 + 1 });
        session.append_summary(4, "Short.").unwrap();
        assert_eq!(harness.kept_thinking(&session), Kept { replies: 2, tokens: 2 + 1 });
        let _ = std::fs::remove_dir_all(&dir);
    }
}

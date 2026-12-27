//! Shorten old results once, with room to spare, see `HarnessTuning::steady_compaction`.
//!
//! The session remembers how far results are shortened and to what size. Everything a request
//! shows of an old result follows from the saved conversation and that mark alone, never from an
//! estimate, so the beginning of the request stays the same until the mark moves.

use std::borrow::Cow;

use super::shorten::old_result;
use super::TokenEstimator;
use crate::message::Message;
use crate::session::ShortenedResults;

/// Characters of an old result that stay, the most first. Below the last size a result says too
/// little to be useful, and a summary of the oldest turns does more good.
const KEEP_CHARS: [usize; 3] = [4_000, 2_000, 1_000];

/// Only shorten results still visible after the summary. Keep the original indices for callers.
pub(crate) fn with_shortened_results(messages: &[Message], mark: Option<ShortenedResults>, start: usize) -> Cow<'_, [Message]> {
    let Some(mark) = mark.filter(|mark| mark.through_message > start) else {
        return Cow::Borrowed(messages);
    };
    let mut shown = messages.to_vec();
    for (index, message) in shown.iter_mut().enumerate().take(mark.through_message).skip(start) {
        if let Some(shorter) = old_result(messages, index, mark.keep_chars) {
            *message = shorter;
        }
    }
    Cow::Owned(shown)
}

/// Where the newest `rounds` rounds of calls begin. With 0 rounds, only the results that no reply
/// has followed yet are left alone.
pub(crate) fn newest_rounds_start(messages: &[Message], rounds: usize) -> usize {
    // A correction can arrive after the tools finish, before the model sees the results.
    let last = messages.iter().rev().find(|m| !matches!(m, Message::User { .. }));
    let unanswered = matches!(last, Some(Message::Tool { .. }));
    let is_round = |m: &Message| matches!(m, Message::Assistant { tool_calls, .. } if !tool_calls.is_empty());
    let mut starts = messages.iter().enumerate().rev().filter(|(_, m)| is_round(m)).map(|(index, _)| index);
    match rounds.max(usize::from(unanswered)) {
        0 => messages.len(),
        n => starts.nth(n - 1).unwrap_or(0),
    }
}

/// Move the mark so that the request loses `excess` raw tokens, or as many as it can without
/// touching a message from `end` on. `start` is the first message that is not summarized.
/// Returns `None` when a new mark would not shorten anything.
pub(crate) fn plan_mark(
    messages: &[Message],
    old: Option<ShortenedResults>,
    (start, end): (usize, usize),
    excess: usize,
) -> Option<ShortenedResults> {
    let old = old.filter(|mark| mark.through_message > start);
    let shown = with_shortened_results(messages, old, start);
    let gentlest = old.map_or(KEEP_CHARS[0], |mark| mark.keep_chars);
    let mut best = None;
    for keep_chars in KEEP_CHARS.into_iter().filter(|&chars| chars <= gentlest) {
        let mut saved = 0;
        let mut through_message = old.map_or(start, |mark| mark.through_message);
        for index in start..end.max(through_message) {
            if index >= through_message && saved >= excess {
                break;
            }
            through_message = through_message.max(index + 1);
            if let Some(message) = old_result(messages, index, keep_chars) {
                let before = TokenEstimator::raw_estimate_message(&shown[index]);
                saved += before.saturating_sub(TokenEstimator::raw_estimate_message(&message));
            }
        }
        if saved > 0 {
            best = Some(ShortenedResults { through_message, keep_chars });
        }
        if saved >= excess {
            break;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::ToolCall;

    /// Ten rounds that each read about 7,000 characters.
    fn rounds() -> Vec<Message> {
        let text: String = (0..200).map(|n| format!("line {n:03} of a file with some text\n")).collect();
        let mut messages = vec![Message::user("Read them all")];
        for n in 0..10 {
            let arguments = format!(r#"{{"path":"f{n}.txt"}}"#);
            let call = ToolCall { id: "call_0".into(), name: "read_file".into(), arguments, provider_data: None };
            messages.push(Message::assistant("", None, vec![call]));
            messages.push(Message::tool_result("call_0", "read_file", text.clone(), false));
        }
        messages
    }

    fn tokens(messages: &[Message]) -> usize {
        TokenEstimator::raw_estimate_request(messages, &[])
    }

    #[test]
    fn a_mark_shortens_the_same_way_however_long_the_conversation_gets() {
        let all = rounds();
        let mark = Some(ShortenedResults { through_message: 9, keep_chars: 1_000 });
        let short = with_shortened_results(&all[..11], mark, 0);
        assert!(with_shortened_results(&all, mark, 0).starts_with(&short));
        assert_eq!(short[9..], all[9..11], "nothing from the mark on changes");
        assert!(tokens(&short) < tokens(&all[..11]) - 4 * 1_300);
        assert_eq!(*with_shortened_results(&all, None, 0), all[..]);
        let partial = with_shortened_results(&all, mark, 7);
        assert_eq!(partial[..7], all[..7]);
        assert_eq!(partial[7..11], short[7..]);
        assert!(matches!(with_shortened_results(&all, mark, 9), Cow::Borrowed(_)));
    }

    #[test]
    fn the_mark_goes_no_further_than_it_must_and_cuts_no_more_than_it_must() {
        let all = rounds();
        let end = newest_rounds_start(&all, 2);
        assert_eq!(end, 17);
        let little = plan_mark(&all, None, (0, end), 50).unwrap();
        assert_eq!(little, ShortenedResults { through_message: 3, keep_chars: 4_000 });
        let much = plan_mark(&all, None, (0, end), 7_000).unwrap();
        assert_eq!(much.keep_chars, 2_000);
        assert!(much.through_message < end);
        for mark in [little, much] {
            let view = with_shortened_results(&all, Some(mark), 0);
            assert!(tokens(&all) - tokens(&view) >= if mark == little { 50 } else { 7_000 });
        }
        let most = plan_mark(&all, None, (0, end), usize::MAX).unwrap();
        assert_eq!(most, ShortenedResults { through_message: 17, keep_chars: 1_000 });
    }

    #[test]
    fn a_mark_never_goes_back_until_a_summary_has_passed_it() {
        let all = rounds();
        let old = ShortenedResults { through_message: 9, keep_chars: 2_000 };
        let next = plan_mark(&all, Some(old), (0, 17), 100).unwrap();
        assert_eq!(next, ShortenedResults { through_message: 11, keep_chars: 2_000 });
        assert_eq!(plan_mark(&all, Some(old), (9, 17), 100).unwrap(), ShortenedResults { through_message: 11, keep_chars: 4_000 });
        let done = ShortenedResults { through_message: 17, keep_chars: 1_000 };
        assert_eq!(plan_mark(&all, Some(done), (0, 17), 100), None);
    }

    #[test]
    fn the_newest_rounds_are_counted_from_the_end() {
        let mut all = rounds();
        assert_eq!(newest_rounds_start(&all, 1), 19);
        assert_eq!(newest_rounds_start(&all, 0), 19, "no reply has followed these results yet");
        assert_eq!(newest_rounds_start(&all[..3], 2), 0);
        all.push(Message::user("Thanks. Next?"));
        assert_eq!(newest_rounds_start(&all, 1), 19);
        assert_eq!(newest_rounds_start(&all, 0), 19, "a user message is not a reply to the tools");
        all.push(Message::assistant("Done.", None, vec![]));
        assert_eq!(newest_rounds_start(&all, 0), 23);
    }
}

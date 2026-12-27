//! Make room in the request: shorten old results, then replace the oldest turns by a summary.

mod ask;

use std::borrow::Cow;
use std::sync::atomic::AtomicBool;

use self::ask::OldTurns;
use super::{emit_and_record, strip_inline_thinking, Harness};
use crate::context::{
    build_continuity_section, clean_summary_for_storage, compose_summary_text,
    continuity_added_tokens, continuity_token_budget, excerpt_current_tools,
    find_summarizable_range, newest_rounds_start, newest_user_message, plan_mark,
    shorten_old_tool_results, with_shortened_results, ContextBudget, SummaryStyle, TokenEstimator,
    MAX_SUMMARY_INPUT_CHARS, SUMMARY_ESTIMATED_TOKENS,
};
use crate::error::HarnessError;
use crate::event::{CompactionAction, HarnessEvent};
use crate::message::Message;
use crate::model::Model;
use crate::session::{Session, SessionSummary};
use crate::tool::ToolSpec;

/// How far `steady_compaction` goes below the point where it starts, as a share of that point.
/// With a start at 80% of the window this is 55%.
const STEADY_LOW: f64 = 0.55 / 0.80;
/// Up to this window a summary has to be short. With more room a longer one is better: the model
/// then looks up more often what the summary leaves out.
const SHORT_SUMMARY_WINDOW: usize = 8_192;

/// One attempt to make room, with what it needs along the way.
struct Room<'a> {
    model: &'a dyn Model,
    specs: &'a [ToolSpec],
    budget: &'a ContextBudget,
    cancel: &'a AtomicBool,
    /// What the request may take at most. Room is made before that point is reached.
    hard_limit: usize,
    /// The conversation as it was before this attempt, when a summary may be asked for in it.
    before: Option<Vec<Message>>,
    shortened: bool,
    /// Whether a summary was asked for. A model that gave none is not asked twice in one step.
    asked: bool,
    summarized: bool,
}

/// The size of the next request, in tokens, before and after a person asked for a shorter
/// conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortened {
    pub before: usize,
    pub after: usize,
}

impl Harness {
    /// Replace everything but the newest part of the conversation by a summary, because the person
    /// wants that now. Nothing of the saved conversation is lost. `None` when there is too little to
    /// shorten, or when the model gave no summary.
    pub fn shorten_now(&self, model: &dyn Model, session: &mut Session, cancel: &AtomicBool) -> Result<Option<Shortened>, HarnessError> {
        self.shorten_now_with(model, session, None, cancel)
    }

    /// Same as [`Self::shorten_now`], with optional words from `/compact WORDS` telling the summary
    /// what to keep.
    pub fn shorten_now_with(
        &self,
        model: &dyn Model,
        session: &mut Session,
        focus: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<Option<Shortened>, HarnessError> {
        let specs = self.active_tool_specs(session);
        let budget = self.effective_budget(session);
        let view = self.build_step_view(session, &specs);
        let before = session.estimator().estimate_request(&view, &specs);
        let mut room = Room {
            model,
            specs: &specs,
            budget: &budget,
            cancel,
            // It is only worth it when it frees more than a summary takes.
            hard_limit: usize::MAX,
            before: None,
            shortened: false,
            asked: false,
            summarized: false,
        };
        let end = session.messages().len();
        if !self.summarize_oldest(session, &mut room, &view, before, end, true, focus)? {
            return Ok(None);
        }
        let after = session.estimator().estimate_request(&self.build_step_view(session, &specs), &specs);
        let (tokens_before, tokens_after) = (before, after);
        session.append_event(HarnessEvent::ContextCompacted { action: CompactionAction::SummarizedTurns, tokens_before, tokens_after })?;
        Ok(Some(Shortened { before, after }))
    }

    /// The request for the next step, made smaller when it would not leave room for a reply.
    pub(super) fn make_room(
        &self,
        model: &dyn Model,
        session: &mut Session,
        specs: &[ToolSpec],
        force: bool,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<Vec<Message>, HarnessError> {
        let view = self.build_step_view(session, specs);
        let budget = self.effective_budget(session);
        let added = self.added_tokens(session, &view, specs);
        let threshold = budget.compact_threshold().saturating_sub(added);
        let tokens_before = session.estimator().estimate_request(&view, specs);
        if !force && tokens_before <= threshold {
            return Ok(view);
        }

        let target = if force { threshold.min(tokens_before.saturating_sub(1)) } else { threshold };
        let hard_limit = if force { target } else { budget.usable_tokens().saturating_sub(added) };
        // A server that has just refused this conversation would refuse it with one more message.
        let before = (self.config.tuning.summary_in_place && !force).then(|| view.clone());
        let mut room = Room {
            model,
            specs,
            budget: &budget,
            cancel,
            hard_limit,
            before,
            shortened: false,
            asked: false,
            summarized: false,
        };
        let mut view = if self.config.tuning.steady_compaction {
            self.make_room_for_long(session, &mut room, target)?;
            self.build_step_view(session, specs)
        } else {
            self.make_room_for_now(session, &mut room, view, target)?
        };

        // A wide batch can exceed the remaining window even when every
        // individual tool obeys its cap. Avoid another failing request,
        // without repeating any actions or editing the stored transcript.
        if session.estimator().estimate_request(&view, specs) > hard_limit {
            room.shortened |= excerpt_current_tools(&mut view, session.estimator(), specs, target);
        }

        let action = match (room.shortened, room.summarized) {
            (true, true) => CompactionAction::ShortenedAndSummarized,
            (true, false) => CompactionAction::ShortenedToolResults,
            (false, true) => CompactionAction::SummarizedTurns,
            (false, false) => return Ok(view),
        };
        let tokens_after = session.estimator().estimate_request(&view, specs);
        emit_and_record(session, on_event, HarnessEvent::ContextCompacted { action, tokens_before, tokens_after })?;
        Ok(view)
    }

    /// Shorten and summarize just enough for this request. Shortened results are not remembered.
    fn make_room_for_now(
        &self,
        session: &mut Session,
        room: &mut Room,
        mut view: Vec<Message>,
        target: usize,
    ) -> Result<Vec<Message>, HarnessError> {
        room.shortened = shorten_old_tool_results(&mut view, session.estimator(), room.specs, target);
        let tokens = session.estimator().estimate_request(&view, room.specs);
        if tokens <= target {
            return Ok(view);
        }
        let end = newest_rounds_start(session.messages(), 0);
        if self.summarize_oldest(session, room, &view, tokens - target, end, false, None)? {
            view = self.build_step_view(session, room.specs);
            room.shortened |= shorten_old_tool_results(&mut view, session.estimator(), room.specs, target);
        }
        Ok(view)
    }

    /// Make room well below `target`, and remember it, so that the next steps only add to the
    /// request. The newest rounds of calls stay whole: two of them when that is possible.
    fn make_room_for_long(&self, session: &mut Session, room: &mut Room, target: usize) -> Result<(), HarnessError> {
        let low = (target as f64 * STEADY_LOW) as usize;
        let enough = low + (target - low) / 2;
        for rounds in [2, 1, 0] {
            let end = newest_rounds_start(session.messages(), rounds);
            let view = self.build_step_view(session, room.specs);
            let excess = session.estimator().estimate_request(&view, room.specs).saturating_sub(low);
            let start = session.latest_summary().map_or(0, |s| s.covers_through_message);
            let raw_excess = (excess as f64 / session.estimator().factor()).ceil() as usize;
            if let Some(mark) = plan_mark(session.messages(), session.shortened_results(), (start, end), raw_excess) {
                session.shorten_results(mark)?;
                room.shortened = true;
            }
            let view = self.build_step_view(session, room.specs);
            let tokens = session.estimator().estimate_request(&view, room.specs);
            if tokens <= enough {
                return Ok(());
            }
            if !room.asked && self.summarize_oldest(session, room, &view, tokens - low, end, false, None)? {
                let view = self.build_step_view(session, room.specs);
                if session.estimator().estimate_request(&view, room.specs) <= enough {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// Replace the oldest turns before message `end` by a summary, enough of them to free
    /// `excess` tokens of `view`. Returns whether that happened.
    #[allow(clippy::too_many_arguments)]
    fn summarize_oldest(
        &self,
        session: &mut Session,
        room: &mut Room,
        view: &[Message],
        excess: usize,
        end: usize,
        allow_last_user: bool,
        focus: Option<&str>,
    ) -> Result<bool, HarnessError> {
        let tuning = &self.config.tuning;
        let expected = SUMMARY_ESTIMATED_TOKENS;
        let earlier = session.latest_summary();
        let messages = session.messages();
        let estimator = session.estimator();
        let view_tokens = estimator.estimate_request(view, room.specs);
        let shortened_edge = earlier.is_some_and(|s| s.includes_first)
            || (allow_last_user && end == messages.len()
                && messages.last().is_some_and(|m| m.begins_job() && estimator.estimate_message(m) > room.budget.compact_threshold() / 2));
        let continuity_headroom = if shortened_edge || session.continuity_index().may_emit_before(end) {
            let current = earlier
                .and_then(|summary| {
                    build_continuity_section(
                        messages,
                        session.continuity_index(),
                        summary,
                        room.budget.usable_tokens(),
                        estimator,
                        self.config.secret_hook.as_deref(),
                    )
                })
                .map_or(0, |section| continuity_added_tokens(&section, estimator));
            continuity_token_budget(room.budget.usable_tokens()).saturating_sub(current)
        } else {
            0
        };
        let normal = find_summarizable_range(
            messages,
            earlier,
            view,
            estimator,
            excess + expected + continuity_headroom,
            end,
        );

        let mut includes_first = earlier.is_some_and(|s| s.includes_first);
        let mut covers_through = None;
        let (range, replaced) = match oversized_user_range(messages, earlier, view_tokens, normal, expected, end, room.budget, estimator, allow_last_user) {
            Some((range, replaced, covers, first)) => {
                includes_first |= first;
                covers_through = Some(covers);
                (range, replaced)
            }
            None => match normal {
                Some(found) => found,
                None => return Ok(false),
            },
        };
        let earlier = earlier.map(|s| s.summary.as_str());
        // A summary that frees little would be written again a step later. It is only worth its
        // request when nothing else is left to do.
        let fits = view_tokens <= room.hard_limit;
        if (tuning.steady_compaction || fits) && replaced < 2 * expected {
            return Ok(false);
        }

        let tokens = replaced + earlier.map_or(0, |text| text.chars().count() / 4);
        let old = OldTurns {
            earlier,
            messages,
            range,
            style: SummaryStyle {
                short: self.small(session).is_some() && room.budget.window_tokens <= SHORT_SUMMARY_WINDOW,
                smaller: false,
                max_input_chars: summary_input_chars(room.budget, session.estimator().factor(), tuning.steady_compaction),
            },
            tokens,
            too_wordy: tokens.max(room.budget.window_tokens / 4),
            focus,
        };
        room.asked = true;
        let Some(summary) = self.replacement_for(session, room, view, &old) else { return Ok(false) };
        if room.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(false);
        }
        let summary = clean_summary_for_storage(summary);
        session.append_summary_full(covers_through.unwrap_or(range.1), summary, includes_first)?;
        room.summarized = true;
        Ok(true)
    }

    /// The saved messages as this session sends them.
    pub(super) fn messages_in_view<'a>(&self, session: &'a Session) -> Cow<'a, [Message]> {
        let mark = session.shortened_results().filter(|_| self.config.tuning.steady_compaction);
        let start = session.latest_summary().map_or(0, |s| s.covers_through_message);
        with_shortened_results(session.messages(), mark, start)
    }

    /// The latest summary, with bounded continuity context from compacted turns and a reminder to
    /// read again in a small window.
    pub(super) fn summary_in_view<'a>(&self, session: &'a Session) -> Option<Cow<'a, SessionSummary>> {
        let summary = session.latest_summary()?;
        let usable = self.effective_budget(session).usable_tokens();
        let continuity = build_continuity_section(
            session.messages(),
            session.continuity_index(),
            summary,
            usable,
            session.estimator(),
            self.config.secret_hook.as_deref(),
        );
        let read_again = self.small(session).is_some();
        if continuity.is_none() && !read_again {
            return Some(Cow::Borrowed(summary));
        }
        Some(Cow::Owned(SessionSummary {
            covers_through_message: summary.covers_through_message,
            summary: compose_summary_text(&summary.summary, continuity.as_deref(), read_again),
            includes_first: summary.includes_first,
        }))
    }
}

/// Widen the summary range when a chat is already blocked by an oversized first user message, or
/// (for manual `/compact`) an oversized unanswered user message at the end.
#[allow(clippy::too_many_arguments)]
fn oversized_user_range(
    messages: &[Message],
    earlier: Option<&SessionSummary>,
    view_tokens: usize,
    normal: Option<((usize, usize), usize)>,
    expected: usize,
    end: usize,
    budget: &ContextBudget,
    estimator: &TokenEstimator,
    allow_last_user: bool,
) -> Option<((usize, usize), usize, usize, bool)> {
    let threshold = budget.compact_threshold();
    let normal_replaced = normal.map_or(0, |(_, r)| r);
    if view_tokens <= threshold || view_tokens.saturating_sub(normal_replaced) + expected <= threshold {
        return None;
    }
    let half = threshold / 2;
    let first_user = messages.iter().position(|m| matches!(m, Message::User { .. }))?;
    let newest_user = newest_user_message(messages);
    let last_oversized = allow_last_user
        && end == messages.len()
        && matches!(messages.last(), Some(last @ Message::User { .. }) if estimator.estimate_message(last) > half);

    let first_tokens = estimator.estimate_message(&messages[first_user]);
    if !earlier.is_some_and(|s| s.includes_first)
        && first_tokens > half
        && first_user + 1 <= end
        && (allow_last_user || Some(first_user) != newest_user)
    {
        if let Some(prev) = earlier {
            let covers = prev.covers_through_message.max(first_user + 1);
            return Some(((first_user, first_user + 1), first_tokens, covers, true));
        }
        let range_end = if last_oversized {
            messages.len()
        } else {
            normal.map_or(first_user + 1, |((_, normal_end), _)| normal_end)
        };
        let replaced: usize = messages[first_user..range_end].iter().map(|m| estimator.estimate_message(m)).sum();
        return Some(((first_user, range_end), replaced, range_end, true));
    }

    if last_oversized {
        let body_start = first_user + 1;
        let start = earlier.map_or(body_start, |s| s.covers_through_message.max(body_start));
        let replaced: usize = messages[start..messages.len()].iter().map(|m| estimator.estimate_message(m)).sum();
        return Some(((start, messages.len()), replaced, messages.len(), false));
    }

    None
}

/// How much of the old turns fits into a summary request. A large window gives more to a summary
/// that replaces many turns at once.
fn summary_input_chars(budget: &ContextBudget, factor: f64, many_turns: bool) -> usize {
    const PROMPT_TOKENS: usize = 400;
    let wanted = if many_turns { MAX_SUMMARY_INPUT_CHARS.max(budget.window_tokens / 2) } else { MAX_SUMMARY_INPUT_CHARS };
    let fits = budget.usable_tokens().saturating_sub(PROMPT_TOKENS) as f64 / factor * 4.0;
    wanted.min(fits as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::HarnessConfig;
    use crate::message::{FinishReason, ModelReply};
    use crate::tuning::HarnessTuning;
    use crate::workspace::Workspace;

    /// Writes a summary of `self.0` words, whatever it is asked.
    struct Wordy(usize);

    impl Model for Wordy {
        fn complete(&self, _: &[Message], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
            Ok(ModelReply {
                content: "word ".repeat(self.0),
                reasoning: None,
                tool_calls: Vec::new(),
                finish_reason: FinishReason::Stop,
                usage: None,
                provider_data: None,
            })
        }
    }

    /// The view before and after room was made in a session whose second message is `asked`, and
    /// that session. An earlier summary has passed the first one.
    fn make_room(label: &str, asked: String, words: usize, tuning: HarnessTuning) -> (Vec<Message>, Vec<Message>, Session) {
        let folder = std::env::temp_dir().join(format!("eva-compaction-{label}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let harness = Harness::new(Workspace::new(&folder).unwrap(), HarnessConfig { tuning, ..HarnessConfig::default() });
        let mut session = Session::create(&folder, "wordy").unwrap();
        let said = |text: String| Message::assistant(text, None, Vec::new());
        let long_note = "A long note. ".repeat(2_150 - asked.len() / 13);
        for message in [Message::user("Hello"), said("Hello".into()), Message::user(asked), said("A short note. ".repeat(20)), said(long_note)] {
            session.append_message(message).unwrap();
        }
        session.append_summary(2, "They said hello.").unwrap();
        let before = harness.model_view(&session);
        let after = harness.make_room(&Wordy(words), &mut session, &[], false, &AtomicBool::new(false), &mut |_| {}).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(session.latest_summary().unwrap().covers_through_message, 4, "it had to make room");
        (before, after, session)
    }

    #[test]
    fn a_correction_after_tools_keeps_the_unanswered_round_on_resume() {
        let folder = std::env::temp_dir().join(format!("eva-correction-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut session = Session::create(&folder, "work").unwrap();
        session.append_message(Message::user("Check the references.")).unwrap();
        let calls: Vec<_> = (0..12).map(|i| crate::ToolCall {
            id: format!("c{i}"), name: "read_page".into(), arguments: "{}".into(), provider_data: None,
        }).collect();
        session.append_message(Message::assistant("", None, calls.clone())).unwrap();
        for call in &calls {
            session.append_message(Message::tool_result(&call.id, &call.name, "some text\n".repeat(280), false)).unwrap();
        }
        let correction = Message::user("Only use the primary sources.");
        session.append_message(correction.clone()).unwrap();
        let limit = ContextBudget::default().usable_tokens();
        assert!(session.estimator().estimate_request(session.messages(), &[]) > limit);
        for tuning in [HarnessTuning::everywhere(), HarnessTuning::default()] {
            let harness = Harness::new(Workspace::new(&folder).unwrap(), HarnessConfig { tuning, ..Default::default() });
            let mut resumed = Session::load(&folder, "work").unwrap();
            let view = harness.make_room(&Wordy(10), &mut resumed, &[], false, &AtomicBool::new(false), &mut |_| {}).unwrap();
            assert!(resumed.latest_summary().is_none(), "the model has not seen the results yet");
            assert_eq!(view.last(), Some(&correction));
            let start = view.len() - calls.len() - 2;
            assert_eq!(view[start], session.messages()[1]);
            for (call, result) in calls.iter().zip(&view[start + 1..]) {
                assert!(matches!(result, Message::Tool { tool_call_id, .. } if tool_call_id == &call.id));
            }
            assert!(resumed.estimator().estimate_request(&view, &[]) <= limit);
            assert!(resumed.shortened_results().is_none(), "only the outgoing copy changes");
            assert_eq!(resumed.messages(), session.messages());
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_newest_message_is_no_room_that_a_summary_can_win() {
        let (before, after, session) = make_room("long", "Keep every name. ".repeat(550), 1_800, HarnessTuning::default());
        let size = |view: &[Message]| session.estimator().estimate_request(view, &[]);
        assert!(size(&after) < size(&before), "{} tokens became {}", size(&before), size(&after));
    }

    #[test]
    fn a_person_can_shorten_a_conversation_that_still_has_room() {
        let folder = std::env::temp_dir().join(format!("eva-compaction-now-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for tuning in [HarnessTuning::default(), HarnessTuning { steady_compaction: true, ..HarnessTuning::default() }] {
            let _ = std::fs::remove_file(folder.join("now.jsonl"));
            let harness = Harness::new(Workspace::new(&folder).unwrap(), HarnessConfig { tuning, ..HarnessConfig::default() });
            let mut session = Session::create(&folder, "now").unwrap();
            let go = AtomicBool::new(false);
            session.append_message(Message::user("Hello")).unwrap();
            session.append_message(Message::assistant("Hello", None, Vec::new())).unwrap();
            assert_eq!(harness.shorten_now(&Wordy(800), &mut session, &go).unwrap(), None, "there is nothing to win yet");
            for n in 0..8 {
                session.append_message(Message::user(format!("Question {n}"))).unwrap();
                session.append_message(Message::assistant(format!("Answer {n}. ").repeat(300), None, Vec::new())).unwrap();
            }
            let size = |session: &Session| session.estimator().estimate_request(&harness.model_view(session), &[]);
            let before = size(&session);
            let done = harness.shorten_now(&Wordy(800), &mut session, &go).unwrap().unwrap();
            assert!(done.before >= before && done.after < before / 2, "{done:?}");
            let again = Session::load(&folder, "now").unwrap();
            assert!(size(&again) < before / 2 && again.messages().len() == 18, "the next request is shorter, and nothing is lost");
            let view = harness.model_view(&again);
            assert!(matches!(view.last(), Some(Message::Assistant { content, .. }) if content.starts_with("Answer 7")), "the newest answer stays");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_finished_summary_is_used_whatever_it_replaces() {
        let (.., session) = make_room("short", "Keep every name.".into(), 800, HarnessTuning::default());
        assert_eq!(session.latest_summary().unwrap().summary, "word ".repeat(800).trim());
    }

    #[test]
    fn stopping_a_manual_shortening_keeps_the_conversation_unchanged() {
        struct StopsMidReply;
        impl Model for StopsMidReply {
            fn complete(&self, _: &[Message], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
                unreachable!()
            }
            fn complete_stream(
                &self,
                _: &[Message],
                _: &[ToolSpec],
                cancel: &AtomicBool,
                _: &mut dyn FnMut(&str),
                _: &mut dyn FnMut(&str),
            ) -> Result<ModelReply, HarnessError> {
                cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(ModelReply {
                    content: String::new(),
                    reasoning: None,
                    tool_calls: Vec::new(),
                    finish_reason: FinishReason::Stop,
                    usage: None,
                    provider_data: None,
                })
            }
        }
        let folder = std::env::temp_dir().join(format!("eva-compaction-stop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let harness = Harness::new(Workspace::new(&folder).unwrap(), HarnessConfig::default());
        let mut session = Session::create(&folder, "stop").unwrap();
        for n in 0..8 {
            session.append_message(Message::user(format!("Question {n}"))).unwrap();
            session.append_message(Message::assistant(format!("Answer {n}. ").repeat(300), None, Vec::new())).unwrap();
        }
        let cancel = AtomicBool::new(false);
        assert_eq!(harness.shorten_now(&StopsMidReply, &mut session, &cancel).unwrap(), None);
        assert!(session.latest_summary().is_none(), "a stopped shortening must not write an excerpt");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_chat_blocked_by_an_oversized_first_message_recovers_with_compact_or_next_message() {
        struct ShortModel;
        impl Model for ShortModel {
            fn complete(&self, messages: &[Message], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
                let is_summary = messages.first().is_some_and(|m| matches!(m, Message::System { content } if content.contains("summary")));
                let content = if is_summary { "Short summary of huge paste.".into() } else { "Hi there.".into() };
                Ok(ModelReply { content, reasoning: None, tool_calls: Vec::new(), finish_reason: FinishReason::Stop, usage: None, provider_data: None })
            }
        }
        let folder = std::env::temp_dir().join(format!("eva-compaction-blocked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let huge = "line of pasted data 0123456789\n".repeat(1_500);
        let tuning = HarnessTuning::in_a_folder();
        let cfg = HarnessConfig { context_budget: ContextBudget::new(8_192, 1_024, 0.80), tuning, ..HarnessConfig::default() };
        let harness = Harness::new(Workspace::new(&folder).unwrap(), cfg);
        let go = AtomicBool::new(false);

        // 1) Huge first message alone recovers via /compact (shorten_now).
        let mut s1 = Session::create(&folder, "blocked1").unwrap();
        s1.append_message(Message::user(huge.clone())).unwrap();
        let done = harness.shorten_now(&ShortModel, &mut s1, &go).unwrap().expect("must shorten huge first message");
        assert!(done.after < 2_000 && done.after < done.before / 4, "{done:?}");
        let reloaded = Session::load(&folder, "blocked1").unwrap();
        assert!(reloaded.estimator().estimate_request(&harness.model_view(&reloaded), &[]) < 2_000);

        // 2) Huge first message alone recovers on the next user message.
        let mut s2 = Session::create(&folder, "blocked2").unwrap();
        s2.append_message(Message::user(huge.clone())).unwrap();
        let mut compacted = false;
        let out = harness
            .run_turn(&ShortModel, &mut s2, "say hi", &mut crate::approval::ApprovalGate::allow_all(), &go, &mut |ev| {
                compacted |= matches!(ev, HarnessEvent::ContextCompacted { .. });
            })
            .unwrap();
        assert!(compacted && out.answer == "Hi there.");
        assert!(s2.estimator().estimate_request(&harness.model_view(&s2), &[]) < 2_000);

        // 3) Earlier turns + huge unanswered last message recovers via /compact, keeping first user message.
        let mut s3 = Session::create(&folder, "blocked3").unwrap();
        s3.append_message(Message::user("Remember port 8417.")).unwrap();
        s3.append_message(Message::assistant("OK", None, Vec::new())).unwrap();
        s3.append_message(Message::user(huge)).unwrap();
        let done = harness.shorten_now(&ShortModel, &mut s3, &go).unwrap().expect("must shorten huge last message");
        assert!(done.after < 2_000 && done.after < done.before / 4, "{done:?}");
        let view = harness.model_view(&s3);
        assert!(view.iter().any(|m| matches!(m, Message::User { content, .. } if content.contains("8417"))));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn shorten_now_with_passes_focus_words_to_the_summary_request() {
        use std::sync::Mutex;
        struct Seen(Mutex<Vec<String>>);
        impl Model for Seen {
            fn complete(&self, messages: &[Message], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
                let text = messages
                    .iter()
                    .map(|m| match m {
                        Message::System { content } => content.to_string(),
                        Message::User { content, .. } => content.to_string(),
                        Message::Assistant { content, .. } => content.to_string(),
                        Message::Tool { content, .. } => content.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                self.0.lock().unwrap().push(text);
                Ok(ModelReply {
                    content: "Kept the names.".into(),
                    reasoning: None,
                    tool_calls: Vec::new(),
                    finish_reason: FinishReason::Stop,
                    usage: None,
                    provider_data: None,
                })
            }
        }
        let folder = std::env::temp_dir().join(format!("eva-compaction-focus-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let harness = Harness::new(Workspace::new(&folder).unwrap(), HarnessConfig::default());
        let mut session = Session::create(&folder, "focus").unwrap();
        for n in 0..8 {
            session.append_message(Message::user(format!("Question {n}: {}", "details ".repeat(80)))).unwrap();
            session.append_message(Message::assistant(format!("Answer {n}: {}", "reply ".repeat(80)), None, Vec::new())).unwrap();
        }
        let seen = Seen(Mutex::new(Vec::new()));
        let done = harness.shorten_now_with(&seen, &mut session, Some("keep the names"), &AtomicBool::new(false)).unwrap();
        assert!(done.is_some());
        let prompts = seen.0.lock().unwrap();
        assert!(prompts.iter().any(|p| p.contains("keep the names")), "{prompts:?}");
        let _ = std::fs::remove_dir_all(&folder);
    }
}

//! The "/" commands of a folder chat that lead further: a plan, a goal, another folder.

use super::{goal_state, FolderSide};
use crate::chat::commands::shared::Then;
use crate::chat::{helper, short_folder};
use crate::full_access::Standing;
use eva_harness::{Message as Said, FROM_EVA};
use eva_tui::{Answer, Keys, Message, Paint, Screen};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::PathBuf;

const GOAL: &str = include_str!("../../chat/commands/goal.md");
/// So many automatic follow-up answers in a row after the first turn of one goal.
/// Then the person says whether it goes on.
pub(super) const ROUNDS: u32 = 50;

/// Explicit origin of a turn in a local folder chat. Never inferred from message text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TurnOrigin {
    /// A genuine message written by the person (or non-goal command such as `/plan` or `/retry`).
    Owner,
    /// First turn of a `/goal <text>` command explicitly started by the person.
    GoalStart,
    /// Explicit `/goal go on` or `/goal resume` command started by the person.
    GoalResume,
    /// Automatic continuation step dispatched by Eva's local goal loop (`FROM_EVA`).
    GoalAuto,
    /// One chance to rerun an outstanding failed check before accepting completion.
    GoalCheck,
}

impl TurnOrigin {
    pub(super) fn is_goal(self) -> bool {
        self != Self::Owner
    }

    pub(super) fn is_automatic(self) -> bool {
        matches!(self, Self::GoalAuto | Self::GoalCheck)
    }
}

/// A queued goal turn waiting for the local folder loop when no owner message has priority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PendingGoal {
    pub(super) origin: TurnOrigin,
    pub(super) generation: u64,
    pub(super) message: Message,
}

/// Snapshot captured before writing `.goal` prior to a turn so rollback/discard leaves no stale state.
pub(super) struct GoalTurnRollback {
    assigned_first_turn: bool,
    previous_saved: Option<goal_state::SavedGoal>,
    previous_rounds: u32,
    session_path: PathBuf,
}

/// What Eva works on by herself.
pub(super) struct Goal {
    pub(super) text: String,
    pub(super) rounds: u32,
    pub(super) waits: bool,
    /// First job turn number of this goal in kept evidence numbering (`1`-based).
    pub(super) first_turn: Option<u64>,
}

/// What an answer says about the goal in its last line.
#[derive(Debug, PartialEq, Eq)]
enum Says {
    Reached,
    Waits,
    Nothing,
}

fn says(answer: &str) -> Says {
    let last = answer.lines().rev().map(|line| line.trim_matches(|c: char| !c.is_alphanumeric())).find(|line| !line.is_empty());
    match last {
        Some("GOAL REACHED") => Says::Reached,
        Some("GOAL WAITS") => Says::Waits,
        _ => Says::Nothing,
    }
}

impl Goal {
    pub(super) fn shown(&self) -> String {
        if self.waits { format!("waiting · {}", self.text) } else { self.text.clone() }
    }

    pub(super) fn start_text(text: &str) -> String {
        format!("{}\n\n{text}", GOAL.trim_end())
    }

    fn start_message(&self) -> Message {
        let mut message = Message::from(Self::start_text(&self.text));
        message.plain = true;
        message
    }

    pub(super) fn resume_text(text: &str) -> String {
        format!("Go on with the goal: {text}\nThe last line says GOAL REACHED once it is reached and checked, or GOAL WAITS when only the person can help.")
    }

    fn resume_message(&self) -> Message {
        let mut message = Message::from(Self::resume_text(&self.text));
        message.plain = true;
        message
    }

    fn auto_message(&self) -> Message {
        let mut message = Message::from(format!("{FROM_EVA} {}", Self::resume_text(&self.text)));
        message.plain = true;
        message
    }

    pub(super) fn saved_record(&self, session_id: &str) -> Option<goal_state::SavedGoal> {
        Some(goal_state::SavedGoal {
            version: goal_state::SCHEMA_VERSION,
            session_id: session_id.into(),
            text: self.text.clone(),
            rounds: self.rounds,
            first_turn: self.first_turn?,
        })
    }
}

impl FolderSide {
    /// Open another folder, as `--add-dir` does.
    pub(super) fn add_folder<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>, path: &str) -> io::Result<()> {
        let opened = self.asking.opened();
        if path.is_empty() {
            let folders = opened.folders();
            let more = folders.iter().map(|folder| format!(", {}", short_folder(folder))).collect::<String>();
            return screen.say(&format!("Eva works in {}{more}. /add-dir and a path opens another.", short_folder(&self.root)), Paint::dim);
        }
        for path in eva_tui::named_paths(path, helper::home().as_deref()) {
            match opened.add(&self.root.join(&path)) {
                Ok(folder) => screen.say(&format!("Eva also works in {} now, by the same rules.", short_folder(&folder)), Paint::dim)?,
                Err(why) => screen.say(&format!("{} cannot be opened: {why}", path.display()), Paint::bad)?,
            }
        }
        Ok(())
    }

    /// Leave this conversation as it is and begin one in another folder.
    pub(super) fn other_folder<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, path: &str) -> io::Result<Then> {
        let named = eva_tui::named_paths(path, helper::home().as_deref());
        let Some(path) = named.first().map(|path| self.root.join(path)) else { return Ok(Then::Stay) };
        match path.canonicalize() {
            Ok(folder) if folder.is_dir() => {
                if self.asking.full() && !self.asking.full_goes_along() && !Standing::here().begins(&folder) {
                    let why = if self.asking.full_only_in_this_chat() {
                        "Full access ends with this conversation."
                    } else {
                        "Full access was chosen for the folder you leave."
                    };
                    screen.say(&format!("{why} /yolo turns it on in the next folder."), Paint::warn)?;
                }
                self.next = Some(folder);
                return Ok(Then::Leave);
            }
            Ok(_) => screen.say(&format!("{} is no folder.", path.display()), Paint::bad)?,
            Err(why) => screen.say(&format!("{} cannot be opened: {why}", path.display()), Paint::bad)?,
        }
        Ok(Then::Stay)
    }

    /// After a plan the person says whether Eva does it.
    pub(super) fn after_plan<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, waiting: &mut VecDeque<Message>) -> io::Result<()> {
        let answers = [('y', "Yes, do it"), ('c', "Change the plan first"), ('n', "No, only talk on")];
        let answer = screen.choose("Do it like this?", &answers, || None)?;
        self.asking.plan(answer == Answer::Key('c'));
        self.show(screen);
        match answer {
            Answer::Key('y') => waiting.push_front("Do it as planned.".into()),
            Answer::Key('c') => screen.say("Write what should be different. Eva still changes nothing.", Paint::dim)?,
            _ => {}
        }
        Ok(())
    }

    /// Reset in-memory goal runtime state and invalidate any pending automatic steps.
    /// Does not delete the previous session's sidecar on disk.
    pub(super) fn reset_goal_runtime(&mut self) {
        self.goal_generation = self.goal_generation.wrapping_add(1);
        self.goal = None;
        self.pending_goal = None;
        self.facts.goal.clear();
    }

    /// Restore a validated saved goal on explicit same-chat, same-workspace reopen.
    /// Always restored paused and never schedules automatic work.
    pub(super) fn restore_paused_goal(&mut self, saved: goal_state::SavedGoal) {
        self.goal_generation = self.goal_generation.wrapping_add(1);
        self.pending_goal = None;
        let goal = Goal {
            text: saved.text,
            rounds: saved.rounds,
            waits: true,
            first_turn: Some(saved.first_turn),
        };
        self.facts.goal = goal.shown();
        self.goal = Some(goal);
    }

    pub(super) fn clear_saved_goal_sidecar(&mut self) {
        if let Some(session) = self.saved.current() {
            if goal_state::workspace_matches_existing(session, &self.root) {
                self.goal_storage.record(goal_state::clear(session.path()));
            }
        }
    }

    pub(super) fn persist_goal_for_session(&mut self) {
        let (Some(session), Some(goal)) = (self.saved.current(), self.goal.as_ref()) else { return };
        if !goal_state::workspace_matches_existing(session, &self.root) {
            return;
        }
        if let Some(saved) = goal.saved_record(session.id()) {
            self.goal_storage.record(goal_state::save(session, &saved));
        }
    }

    /// Persist the goal sidecar right before work at lazy session open (both model and program turns).
    pub(super) fn prepare_goal_before_work(&mut self, origin: TurnOrigin) -> Option<GoalTurnRollback> {
        if !origin.is_goal() {
            return None;
        }
        let session = self.saved.current()?;
        let session_id = session.id().to_string();
        let session_path = session.path().to_path_buf();
        let next_turn = goal_state::next_turn_number(session);
        let workspace_ok = goal_state::workspace_matches_existing(session, &self.root);
        let previous_saved = workspace_ok.then(|| goal_state::read_raw(&session_path)).flatten();
        let (assigned_first_turn, previous_rounds, to_save) = {
            let goal = self.goal.as_mut()?;
            let assigned = goal.first_turn.is_none();
            let prev_rounds = goal.rounds;
            if assigned {
                goal.first_turn = Some(next_turn);
            }
            (assigned, prev_rounds, goal.saved_record(&session_id))
        };
        if !workspace_ok {
            self.goal_storage.could_not_save();
        } else if let (Some(session), Some(saved)) = (self.saved.current(), to_save) {
            self.goal_storage.record(goal_state::save(session, &saved));
        }
        Some(GoalTurnRollback {
            assigned_first_turn,
            previous_saved,
            previous_rounds,
            session_path,
        })
    }

    /// Undo a pre-work goal write if the turn was rolled back before being recorded in the session.
    pub(super) fn rollback_goal_turn(&mut self, rollback: Option<GoalTurnRollback>) {
        let Some(rb) = rollback else { return };
        if let Some(goal) = self.goal.as_mut() {
            if rb.assigned_first_turn {
                goal.first_turn = None;
            }
            goal.rounds = rb
                .previous_saved
                .as_ref()
                .map_or(rb.previous_rounds, |prev| prev.rounds);
        }
        let Some(session) = self.saved.current() else { return };
        if !goal_state::workspace_matches_existing(session, &self.root) {
            return;
        }
        if rb.assigned_first_turn {
            match rb.previous_saved {
                Some(prev) if prev.session_id == session.id() => {
                    self.goal_storage.record(goal_state::save(session, &prev));
                }
                _ => {
                    self.goal_storage.record(goal_state::clear(&rb.session_path));
                }
            }
        } else if let Some(prev) = rb.previous_saved {
            if prev.session_id == session.id() {
                self.goal_storage.record(goal_state::save(session, &prev));
            }
        }
    }

    /// Pause any active goal, cancel any queued automatic step, and persist the paused state.
    pub(super) fn pause_goal<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        self.pending_goal = None;
        self.goal_generation = self.goal_generation.wrapping_add(1);
        let was_active = match self.goal.as_mut() {
            Some(goal) => {
                let active = !goal.waits;
                goal.waits = true;
                self.facts.goal = goal.shown();
                active
            }
            None => return Ok(()),
        };
        self.persist_goal_for_session();
        self.show(screen);
        if was_active {
            screen.say("The goal waits. /goal go on continues.", Paint::warn)?;
        }
        Ok(())
    }

    /// Take the next pending goal turn only if it still belongs to the active goal generation.
    pub(super) fn take_pending_goal(&mut self) -> Option<PendingGoal> {
        let pending = self.pending_goal.take()?;
        if pending.generation != self.goal_generation {
            return None;
        }
        if self.goal.as_ref().is_none_or(|goal| goal.waits) {
            return None;
        }
        Some(pending)
    }

    /// `/goal` and a sentence, or go on and off.
    pub(super) fn set_goal<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, wanted: &str) -> io::Result<Then> {
        let wanted = wanted.trim();
        match wanted.to_lowercase().as_str() {
            "" => match &self.goal {
                Some(goal) => {
                    let state = if goal.waits { " (paused)" } else { "" };
                    screen.say(&format!("Goal{state}: {}. /goal go on, or /goal off.", goal.text), Paint::dim)?;
                }
                None => screen.say("There is no goal. /goal and a sentence sets one, and Eva works on until it is reached.", Paint::dim)?,
            },
            "off" | "stop" => {
                self.reset_goal_runtime();
                self.clear_saved_goal_sidecar();
                self.show(screen);
                screen.say("The goal is off.", Paint::dim)?;
            }
            "go on" | "resume" => {
                if self.goal.is_none() {
                    screen.say("There is no goal.", Paint::dim)?;
                } else if self.asking.plans() {
                    screen.say(
                        "Planning mode (/plan) is on, so /goal cannot continue yet. Finish the plan or run /ask first.",
                        Paint::warn,
                    )?;
                } else {
                    self.goal_generation = self.goal_generation.wrapping_add(1);
                    let generation = self.goal_generation;
                    let message = {
                        let goal = self.goal.as_mut().expect("checked above");
                        goal.rounds = 0;
                        goal.waits = false;
                        self.facts.goal = goal.shown();
                        goal.resume_message()
                    };
                    self.pending_goal = Some(PendingGoal {
                        origin: TurnOrigin::GoalResume,
                        generation,
                        message,
                    });
                    self.show(screen);
                }
            }
            _ => {
                if self.asking.plans() {
                    screen.say(
                        "Planning mode (/plan) is on, so Eva cannot start a /goal loop yet. Finish the plan or run /ask first.",
                        Paint::warn,
                    )?;
                } else if wanted.len() > goal_state::MAX_GOAL_TEXT_BYTES {
                    screen.say("That goal is too long to save. Shorten it and try again.", Paint::bad)?;
                } else {
                    self.clear_saved_goal_sidecar();
                    self.goal_generation = self.goal_generation.wrapping_add(1);
                    let generation = self.goal_generation;
                    let goal = Goal {
                        text: wanted.into(),
                        rounds: 0,
                        waits: false,
                        first_turn: None,
                    };
                    let message = goal.start_message();
                    self.facts.goal = goal.shown();
                    self.goal = Some(goal);
                    self.pending_goal = Some(PendingGoal {
                        origin: TurnOrigin::GoalStart,
                        generation,
                        message,
                    });
                    self.show(screen);
                    screen.say("Eva works on until this is reached. Esc stops her, /goal off ends it.", Paint::dim)?;
                }
            }
        }
        Ok(Then::Stay)
    }

    /// After an explicit goal answer: accept completion, pause on intervention/stop/wait/limit, or
    /// schedule the next automatic `FROM_EVA` step. Ordinary owner turns never enter here.
    pub(super) fn toward_goal<K: Keys, W: Write>(
        &mut self,
        screen: &mut Screen<K, W>,
        origin: TurnOrigin,
        by_itself: bool,
        before_messages: usize,
        waiting: &mut VecDeque<Message>,
    ) -> io::Result<()> {
        if !origin.is_goal() {
            return Ok(());
        }
        if self.goal.as_ref().is_none_or(|goal| goal.waits) {
            self.pending_goal = None;
            return Ok(());
        }
        if self.asking.plans() {
            return self.pause_goal(screen);
        }
        let last = self.saved.current().and_then(|session| {
            if session.messages().len() <= before_messages {
                return None;
            }
            match session.messages().last() {
                Some(Said::Assistant { content, .. }) => Some(says(content)),
                _ => None,
            }
        });
        if !by_itself || !waiting.is_empty() || matches!(last, None | Some(Says::Waits)) {
            return self.pause_goal(screen);
        }
        let recheck = last == Some(Says::Reached);
        if recheck {
            let failed = self.goal.as_ref().and_then(|goal| goal.first_turn)
                .zip(self.saved.current())
                .is_some_and(|(first, session)| {
                    eva_harness::Kept::beside(session.path()).has_unresolved_test_failure_since(first)
                });
            if !failed {
                self.reset_goal_runtime();
                self.clear_saved_goal_sidecar();
                self.show(screen);
                return screen.say("Eva says that the goal is reached.", Paint::bold);
            }
            screen.say("A test failed during this goal and has not passed since the last change.", Paint::warn)?;
            if origin == TurnOrigin::GoalCheck {
                return self.pause_goal(screen);
            }
        }
        let Some(goal) = self.goal.as_mut() else { return Ok(()) };
        if goal.rounds >= ROUNDS {
            return self.pause_goal(screen);
        }
        goal.rounds += 1;
        let mut message = goal.auto_message();
        if recheck {
            message.text.push_str("\nA test failed during this goal. Check the failure, fix what remains and rerun the failing test. If you cannot do that, explain why and end with GOAL WAITS.");
        }
        self.persist_goal_for_session();
        self.pending_goal = Some(PendingGoal {
            origin: if recheck { TurnOrigin::GoalCheck } else { TurnOrigin::GoalAuto },
            generation: self.goal_generation,
            message,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests;

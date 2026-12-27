//! What the harness adds to the caller's prompt: working rules and facts about the place.
use super::core_set::COMMAND_TOOLS;
use super::Harness;
use crate::instructions::{core_rules, introduced};
use crate::message::Message;
use crate::session::Session;
use crate::work_context;
use std::sync::Mutex;

/// The facts of the running turn, with the context window they were made for.
#[derive(Default)]
pub(super) struct Place(Mutex<Option<(usize, String)>>);

impl Harness {
    /// Add `note` to the system message of every request, below those that are there. It is not saved with the conversation,
    /// because it is about how this harness is used and can be wrong when the chat goes on elsewhere.
    pub fn with_standing_note(mut self, note: impl Into<String>) -> Self {
        self.standing_notes.push(note.into());
        self
    }

    /// Replace or clear the unsaved standing note for subsequent turns.
    pub fn set_standing_note(&mut self, note: Option<String>) {
        self.turn_note = note;
    }

    /// Current unsaved standing note, if any.
    pub fn standing_note(&self) -> Option<&str> {
        self.turn_note.as_deref()
    }

    /// What the caller tells the model, as the conversation has it. One that began without a prompt
    /// goes on with that of the caller, which is sent with each request and not saved.
    pub(super) fn callers_prompt<'a>(&'a self, session: &'a Session) -> Option<&'a str> {
        match session.messages().first() {
            Some(Message::System { content }) => Some(content),
            _ => self.config.system_prompt.as_deref(),
        }
    }

    pub(super) fn unsaved_prompt(&self, session: &Session) -> Option<String> {
        if matches!(session.messages().first(), Some(Message::System { .. })) {
            return None;
        }
        self.small(session).map(|small| self.small_prompt(small, session)).or_else(|| self.config.system_prompt.clone())
    }

    /// Those notes, and which places a person opened. Older chats saved some of them in their prompt.
    pub(super) fn standing(&self, session: &Session) -> Option<String> {
        let saved = self.callers_prompt(session).unwrap_or_default();
        let notes = self.standing_notes.iter().filter(|note| !saved.contains(note.as_str()));
        let notes: Vec<String> = notes.cloned().chain(self.turn_note.clone()).chain(self.workspace.opened_words()).collect();
        (!notes.is_empty()).then(|| notes.join("\n\n"))
    }

    /// The built-in instructions, unless `core` replaces them.
    pub(super) fn sends_builtin(&self) -> bool {
        self.config.use_builtin_instructions && !self.config.tuning.core
    }

    pub(super) fn sends_guidance(&self) -> bool {
        self.config.tuning.core || self.config.tuning.work_context
    }

    pub(super) fn rules_text(&self, session: &Session) -> Option<String> {
        if self.config.without_rules || !self.config.tuning.core {
            return None;
        }
        // Plugin tools are of the same kind, but they do not run the project's checks.
        let can_run = self.tools.iter().chain(&self.listed_tools).any(|t| COMMAND_TOOLS.contains(&t.name()));
        let can_change = self.has_file_write_tool();
        let rules = core_rules(can_change, can_run);
        // Older chats saved a note in place of a prompt, and it does not say who Eva is.
        let begins_as = |prompt: &str, note: &String| prompt.lines().next() == note.lines().next();
        let has_prompt = self.callers_prompt(session).is_some_and(|prompt| !self.standing_notes.iter().any(|note| begins_as(prompt, note)));
        Some(if has_prompt { rules } else { introduced(&rules) })
    }

    /// Look at the folder again: a new turn starts.
    pub(super) fn forget_place(&self) {
        *self.place.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub(super) fn without_secrets(&self, text: String) -> String {
        match &self.config.secret_hook {
            Some(hook) => hook.scrub_output(&text),
            None => text,
        }
    }

    /// Facts about the folder, the same for every request of a turn.
    fn place_text(&self, session: &Session) -> Option<String> {
        if !self.config.tuning.work_context {
            return None;
        }
        let window = self.effective_budget(session).window_tokens;
        let mut place = self.place.0.lock().unwrap_or_else(|e| e.into_inner());
        if place.as_ref().is_none_or(|(known, _)| *known != window) {
            let clean = |text: String| self.without_secrets(text);
            *place = Some((window, work_context::describe(&self.workspace, window, &clean)));
        }
        place.as_ref().map(|(_, text)| text.clone())
    }

    /// The prompt when it is not saved, rules, facts, the standing notes and `rest`, in the order that keeps the start of the request the same.
    pub(super) fn with_guidance(&self, session: &Session, rest: Option<String>) -> Option<String> {
        let parts = [self.unsaved_prompt(session), self.rules_text(session), self.place_text(session), self.standing(session), rest];
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }
}

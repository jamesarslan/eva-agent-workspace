//! What a server has shown about itself. It is kept until the program ends, because a client lives
//! for one turn only, and for a single request when that one has to ask for a shorter answer.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

/// Where a server writes the thinking of its model, and reads it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ThinkingField {
    ReasoningContent,
    Reasoning,
    ReasoningText,
    /// A part of the type `thinking` in `content`, as Mistral documents it.
    Parts,
}

impl ThinkingField {
    /// The name as it stands in a message, or in the refusal of one.
    pub(super) fn name(self) -> &'static str {
        match self {
            ThinkingField::ReasoningContent => "reasoning_content",
            ThinkingField::Reasoning => "reasoning",
            ThinkingField::ReasoningText => "reasoning_text",
            ThinkingField::Parts => "thinking",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Learned {
    /// Where the thinking arrived.
    pub thinking: Option<ThinkingField>,
    /// It did not take thinking in the history.
    pub refuses_thinking: bool,
    /// It did not take a history without thinking.
    pub needs_thinking: bool,
    /// The longest answer it takes a request for.
    pub most_output: Option<u32>,
    /// The effort level it did not take.
    pub refused_effort: Option<String>,
    /// It is llama.cpp, which can say when it begins to read a request.
    pub is_llama: bool,
    /// It did say so.
    pub says_when: bool,
}

/// One model of one service. What is learned about it is the same for every client.
pub(super) struct Known {
    place: (String, String),
}

static ALL: Mutex<BTreeMap<(String, String), Learned>> = Mutex::new(BTreeMap::new());

fn all() -> MutexGuard<'static, BTreeMap<(String, String), Learned>> {
    ALL.lock().unwrap_or_else(|e| e.into_inner())
}

impl Known {
    pub(super) fn new(service: &str, model: &str) -> Self {
        Self { place: (service.to_string(), model.to_string()) }
    }

    pub(super) fn get(&self) -> Learned {
        all().get(&self.place).cloned().unwrap_or_default()
    }

    pub(super) fn learn(&self, change: impl FnOnce(&mut Learned)) {
        change(all().entry(self.place.clone()).or_default());
    }
}

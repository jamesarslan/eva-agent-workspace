//! Which pages the tools found and opened, for a caller that shows where an answer comes from.

use std::sync::Arc;

/// One address that a tool really gave to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenPage {
    /// The address the page was read from, or the one a search named.
    pub url: String,
    /// The address the model asked for, when it led somewhere else.
    pub asked: Option<String>,
    pub title: String,
    /// Whether its text was read. Otherwise a search only named it.
    pub opened: bool,
}

/// Hears about each page as soon as a tool has it, so never about one that could not be read.
pub type PageObserver = Arc<dyn Fn(SeenPage) + Send + Sync>;

//! What a screen can ask about the helpers of a conversation. Whoever sends helpers out answers it.

use super::details::Details;
use eva_tui::panels::{HelperRow, Step};
use std::fmt;
use std::sync::Arc;

/// Every answer comes at once, from what is known now. An unknown id has nothing to show.
pub(crate) trait Helpers: Send + Sync {
    /// All helpers of this conversation in the order in which they began, also those that are done.
    fn rows(&self) -> Vec<HelperRow>;
    /// Its steps so far. The last one can still run.
    fn steps(&self, id: &str) -> Vec<Step>;
    /// Where what a step did and brought can be read.
    fn details(&self, id: &str) -> Option<Details>;
    /// What it wrote last: its words so far while it works, its report when it is done, or why it
    /// brought none.
    fn words(&self, id: &str) -> String;
    /// End this one. The others and the conversation go on.
    fn stop(&self, id: &str);
    /// Time from the first start to the last end among `ids`, when known.
    fn span(&self, _ids: &[&str]) -> Option<std::time::Duration> {
        None
    }
}

/// The same, for the facts of a screen.
#[derive(Clone)]
pub(crate) struct Crew(pub(crate) Arc<dyn Helpers>);

impl fmt::Debug for Crew {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Crew")
    }
}

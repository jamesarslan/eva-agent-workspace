//! Helpers that work side by side on independent parts of a message, and the words in a message
//! that turn them or deeper thinking on.
#![forbid(unsafe_code)]

pub mod directives;
pub mod tasks;

pub use directives::{deepest, words, Directives, Word};
pub use tasks::{
    serial_transport, ApprovalBuilder, CurrentLane, HelperObserver, HelperPlanned, HelperStarted,
    Limits, NoSecrets, Step, TaskTool, UsageHook, MAX_WORKERS, REPORT_NOW, WAITS,
};
pub mod presets;

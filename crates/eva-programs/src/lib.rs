//! Shared discovery, probing, process control, and turn execution for signed-in vendor coding
//! programs (Claude Code, Antigravity via `agy acp`, and the eight ACP coding agents).
//!
//! Each program is the vendor's own unmodified binary using the sign-in it already has on this
//! computer. Eva never reads a token or sign-in file and never passes a flag that skips
//! permission checks.
#![forbid(unsafe_code)]

pub mod catalog;
pub mod claude;
pub mod limits;
pub mod probe;
pub mod process;
pub mod turn;
pub mod words;

pub use catalog::{Agent, ProgramModel};
pub use probe::{Cache, CachedProgram, ProbeResult, SignIn};
pub use process::{
    acp_command, end_tree, hide_console_window, name_of, not_installed, one_line, sentence,
    signed_out, step, step_from_claude, without_folder, Halt, Next, Pipe, Step, ANSWERS,
    LATE_WORDS, NO_SKIPPING,
};
pub use turn::{
    handoff_reach, handoff_summary, run_acp_turn, run_claude_turn, AcpTurnRequest,
    ClaudeTurnRequest, ErrorKind, HandoffReach, ImageBlock, TurnError, TurnHost, TurnNotice,
    TurnOutcome, TurnUpdate,
};

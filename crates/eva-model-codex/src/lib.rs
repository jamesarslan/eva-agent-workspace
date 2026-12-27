//! ChatGPT models for the harness, through Codex's own app server.
//!
//! Eva starts the unmodified `codex` program and talks to `codex app-server` over its standard
//! input and output. Codex uses the sign-in that is already on the computer, or makes one with its
//! own login; Eva never sees it.
//! The model gets Eva's instructions and Eva's tools and nothing else: Codex passes each tool call
//! to Eva, and Eva runs it under its own approvals. Before the first request of a conversation Eva
//! checks that no server, hook or project file of the person's own Codex settings is part of it,
//! and it does not ask the model when one is.
#![forbid(unsafe_code)]

mod account;
mod conversation;
mod failure;
mod isolation;
mod items;
mod login;
mod model;
mod pool;
mod program;
mod server;

pub use account::{account, models, plan_limits, plan_report, ModelInfo};
pub use failure::{
    from_event, from_output, from_text, is_limit, is_of_the_plan, is_sign_in, plan_limit, plan_limit_at,
    plan_limit_for, report_of, safe_sentence, ExecFailure, PlanCredits, PlanLimit, PlanReport, WindowLimit, SIGN_IN,
};
pub use login::{is_code, page, How, Login, Page};
pub use model::{CodexConfig, CodexModel, WINDOW_TOKENS};
pub use pool::Servers;
pub use program::{Running, SignIn, Starter};

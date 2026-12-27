//! One way to talk to every coding agent that speaks the Agent Client Protocol over standard input
//! and output. Nothing here starts a program, opens a file or waits: a caller hands in the lines
//! that came and sends the ones that [`Talk::take_out`] returns.
#![forbid(unsafe_code)]

mod form;
mod programs;
mod talk;
mod wish;

pub use form::{Field, Form};
pub use programs::{skips_questions, Install, Program};
pub use talk::{plain_error, Call, Event, Failure, Hello, Modes, Offer, Opened, Rules, Talk, Usage};
pub use wish::{Permission, Wish, WishKind};

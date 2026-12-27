//! What Eva does with a video file on this computer, before a model sees it: find out what it is
//! and how long it is, cut a part, make a smaller copy, take pictures and the sound out of it.
//!
//! Length and size are read by this crate itself. For everything else it starts `ffmpeg` when it is
//! installed, or the tools that come with a Mac. File names are arguments and never shell text.
#![forbid(unsafe_code)]

mod facts;
mod kit;
mod machine;

pub use facts::{facts, Facts, Kind};
pub use kit::{Kit, Part, Tools};
pub use machine::{Failed, Machine, ThisComputer};

#[cfg(test)]
mod tests;

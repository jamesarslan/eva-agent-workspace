//! Speech for the message box. A page records what the person says and Eva writes it down on a
//! computer of that person. This library has the shapes that the page and Eva exchange and the
//! engines that turn sound into words. The routes are in `eva-daemon`.
#![forbid(unsafe_code)]

pub mod both;
pub mod engine;
pub mod fake;
pub mod files;
mod http;
pub mod languages;
pub mod level;
pub mod measure;
pub mod program;
pub mod serve;
pub mod sound;
pub mod spell;
pub mod take;
pub mod tiny;
pub mod whisper;
pub mod wire;

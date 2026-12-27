//! What the Eva app for the Mac decides, without a window: which Eva it belongs to, where an
//! address goes, what stands in the menus, how the Eva of another computer opens and what the first
//! start does. The program beside this library only draws it.
#![forbid(unsafe_code)]

pub mod computers;
pub mod ears;
pub mod found;
pub mod home;
pub mod links;
pub mod menu;
pub mod notice;
pub mod programs;
pub mod question;
pub mod start;
pub mod voice;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

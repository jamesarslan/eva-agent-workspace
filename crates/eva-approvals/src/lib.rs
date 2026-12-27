//! What an agent asks to do. It reads the request, shows it the way a person would type it, and
//! says why a person must decide.
#![forbid(unsafe_code)]

mod code;
mod cover;
mod judge;
pub mod listing;
mod mode;
mod own;
mod readable;
mod script;
mod second;

pub use cover::*;
pub use judge::*;
pub use mode::*;
pub use own::{changes_eva_in, is_port_of_eva, keeps_data_in, opens_other_evas_on, protect_secret_file, sent_in_chat, serving};
pub use readable::*;
pub use script::{inspect_script, is_own_eva_path, is_private_path, is_remote_path, merge_finding, ScriptReport};
pub use second::{command_to_judge, with_opinion, zone, Zone, RUNS_FROM, STOPS_AT};

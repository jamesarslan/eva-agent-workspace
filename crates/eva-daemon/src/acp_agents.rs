//! The coding agents that speak the Agent Client Protocol: starting one, passing its lines on, and
//! reading what it asks. [`eva_acp`] holds the conversation and [`eva_programs`] holds the shared
//! process/pipe/step machinery used by both the daemon and the folder CLI.
use std::path::Path;
use std::process::Command;

use eva_acp::{Failure, Program};

pub(crate) mod chat;
pub(crate) mod heard;
mod state;
#[cfg(test)]
pub(crate) mod stand_in;
#[cfg(test)]
mod tests;
pub(crate) use state::{list, look};

pub(crate) use eva_programs::{
    end_tree, name_of, one_line, step, Halt, Next, Pipe, Step, ANSWERS, LATE_WORDS, NO_SKIPPING,
};

pub(crate) fn not_installed(program: Program) -> String {
    eva_programs::not_installed(eva_programs::Agent::Acp(program))
}

pub(crate) fn command(program: Program, bin: &Path, folder: &Path) -> Command {
    eva_programs::acp_command(eva_programs::Agent::Acp(program), bin, folder)
}

pub(crate) fn without_folder(
    data: &Path,
    program: Program,
    folder: &Path,
    cmd: &mut Command,
) -> Result<Option<eva_trust::Found>, String> {
    eva_programs::without_folder(data, eva_programs::Agent::Acp(program), folder, cmd)
}

pub(crate) fn sentence(program: Program, why: &Failure) -> String {
    eva_programs::sentence(eva_programs::Agent::Acp(program), why)
}

pub(crate) fn signed_out(program: Program) -> String {
    eva_programs::signed_out(eva_programs::Agent::Acp(program))
}

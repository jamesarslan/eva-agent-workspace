//! SSH machine identities, remote system detection, actions, post-quantum key
//! exchange reporting, and loopback forwards.
#![forbid(unsafe_code)]

use std::fmt;
use std::path::PathBuf;

pub mod address;
pub mod askpass;
pub mod cause;
pub mod eva_way;
pub mod find;
pub mod forward;
pub mod heal;
pub mod host;
pub mod identity;
pub mod other_eva;
pub mod remote;
pub mod signin;

pub use askpass::Secret;
pub use cause::Cause;
pub use forward::{
    link_id, record_name, slot_name, ForwardEntry, LinkRecord, TunnelRecord, UnforwardOutcome,
};
pub use heal::{Place, Repair};
pub use host::{ChildHandle, CommandError, CommandOutput, MachineHost, ProcessInfo, SystemHost};
pub use identity::{
    clean_key_name, explain, identifier, is_pq_kex, machine_key_tag, parse_kex_algorithm,
    posix_revoke_key_command, public_key_tail, shlex_quote, tag_public_key, target, validate_port,
    win_encoded, win_pairing_line, win_pairing_script, win_quote, win_revoke_script,
    MachineSummary, RemoveOutcome, RemoveReport, WIN_KEY_FILE,
};
pub use remote::{
    is_windows_output, win_check_feed, win_feed, win_node_feed, CheckResult, LastCheck,
    NodeScripts, RemoteOs, SystemRecord, POSIX_CHECK_CMD, WIN_DETECT, WIN_POWERSHELL,
};

/// Default remote port for the managed inference node.
pub const NODE_PORT: u16 = 10542;

/// Plain-language message when the OpenSSH client is missing.
pub const NO_SSH: &str =
    "OpenSSH was not found on this computer; install the OpenSSH client, then retry.";

/// Supported post-quantum hybrid key exchange algorithms.
pub const PQ_KEX_ALGORITHMS: &[&str] = &["mlkem768x25519-sha256", "sntrup761x25519-sha512"];

/// OpenSSH `-o` option restricting KEX to post-quantum hybrid algorithms.
pub const PQ_KEX_OPTION: &str =
    "KexAlgorithms=mlkem768x25519-sha256,sntrup761x25519-sha512";

/// Errors returned by machine operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineError {
    /// SSH itself failed, timed out, or could not establish a forward, so
    /// nothing ran on the remote machine.
    Unreachable { message: String, cause: Cause },
    /// The SSH forward opened, but nothing answered on the requested remote port.
    PortClosed {
        host: String,
        remote_port: u16,
        message: String,
    },
    /// Validation, local I/O, or remote command failure.
    Message(String),
}

impl MachineError {
    pub fn port_closed(host: impl Into<String>, remote_port: u16) -> Self {
        let host = host.into();
        let message = format!(
            "Nothing answers on port {remote_port} of {host}; run `eva machines check` to see what is running there."
        );
        Self::PortClosed {
            host,
            remote_port,
            message,
        }
    }

    pub fn is_unreachable(&self) -> bool {
        matches!(self, Self::Unreachable { .. })
    }

    /// Why ssh could not get there, when that is what went wrong.
    pub fn cause(&self) -> Option<Cause> {
        match self {
            Self::Unreachable { cause, .. } => Some(*cause),
            Self::Message(m) if m == NO_SSH => Some(Cause::NoSsh),
            _ => None,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Unreachable { message: m, .. }
            | Self::Message(m)
            | Self::PortClosed { message: m, .. } => m,
        }
    }
}

impl fmt::Display for MachineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for MachineError {}

/// Stateful manager for saved computers, SSH identities, remote actions, and
/// loopback forwards, parameterized over `MachineHost` for testability.
pub struct Machines<H: MachineHost = SystemHost> {
    pub(crate) data_dir: PathBuf,
    pub(crate) host: H,
    pub(crate) scripts: NodeScripts,
}

impl<H: MachineHost> Machines<H> {
    pub fn new(data_dir: impl Into<PathBuf>, host: H) -> Self {
        Self {
            data_dir: data_dir.into(),
            host,
            scripts: NodeScripts::default(),
        }
    }

    pub fn with_scripts(
        data_dir: impl Into<PathBuf>,
        host: H,
        scripts: NodeScripts,
    ) -> Self {
        Self {
            data_dir: data_dir.into(),
            host,
            scripts,
        }
    }

    pub fn data_dir(&self) -> &PathBuf {
        &self.data_dir
    }

    pub fn host(&self) -> &H {
        &self.host
    }
}

#[cfg(test)]
mod tests;

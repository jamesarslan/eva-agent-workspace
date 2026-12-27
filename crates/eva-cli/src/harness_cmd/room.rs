//! A closed room (sandbox) in which another program started Eva, without any network. A missing
//! model or sign-in is not the reason then, and nobody should go and look for one.

use super::run::{Failure, EXIT_BAD_ARGUMENTS, EXIT_ERROR};
use std::io::{self, ErrorKind};
use std::net::UdpSocket;

pub(super) const NO_NETWORK: &str = "The program that started Eva keeps her in a closed room (sandbox) without a network, so she reaches no model: run this command outside of the sandbox, or allow the network in it.";

/// Whether the system forbids every connection. Nothing is sent: this only names a place on this
/// computer. A computer that is offline still allows that.
pub(super) fn has_no_network() -> bool {
    is_forbidden(&UdpSocket::bind("127.0.0.1:0").and_then(|socket| socket.connect("127.0.0.1:9")))
}

fn is_forbidden(tried: &io::Result<()>) -> bool {
    tried.as_ref().is_err_and(|e| e.kind() == ErrorKind::PermissionDenied)
}

/// The failure to reach a model, or the closed room when that is why.
pub(super) fn explained(failure: Failure) -> Failure {
    explain(failure, has_no_network)
}

fn explain(failure: Failure, is_closed: impl FnOnce() -> bool) -> Failure {
    if failure.code != EXIT_BAD_ARGUMENTS && is_closed() { Failure::new(EXIT_ERROR, NO_NETWORK) } else { failure }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_room_is_named_and_not_a_missing_sign_in() {
        let sign_in = || Failure::new(super::super::EXIT_AUTH_ERROR, "Sign in again.");
        let told = explain(sign_in(), || true);
        assert_eq!((told.code, told.message.as_str()), (EXIT_ERROR, NO_NETWORK));
        let told = explain(sign_in(), || false);
        assert_eq!((told.code, told.message.as_str()), (super::super::EXIT_AUTH_ERROR, "Sign in again."));
        let told = explain(Failure::new(EXIT_BAD_ARGUMENTS, "Wrong."), || true);
        assert_eq!(told.message, "Wrong.");
    }

    #[test]
    fn only_a_connection_that_is_forbidden_means_a_closed_room() {
        assert!(is_forbidden(&Err(ErrorKind::PermissionDenied.into())));
        for offline in [ErrorKind::NetworkUnreachable, ErrorKind::HostUnreachable, ErrorKind::ConnectionRefused, ErrorKind::AddrNotAvailable] {
            assert!(!is_forbidden(&Err(offline.into())), "{offline:?}");
        }
        assert!(!is_forbidden(&Ok(())));
    }
}

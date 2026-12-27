//! Why ssh could not sign in, read from what it said.

use serde::{Deserialize, Serialize};

/// The reasons that need different help.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// No OpenSSH client on this computer.
    NoSsh,
    /// Nothing answered: off, asleep or in another network.
    NoAnswer,
    /// The computer answered, but nothing listens there.
    SshOff,
    NameNotFound,
    /// It answered and did not let this user in.
    SignIn,
    /// Its key was never seen before.
    NewKey,
    /// Its key is another one than before.
    ChangedKey,
    /// It takes no connection from here for a while, because sign-ins failed.
    Paused,
    #[default]
    #[serde(other)]
    Other,
}

/// The line between what ssh itself said and what others said through it: the greeting of the other
/// computer, its programs, a computer on the way.
pub(crate) const OTHERS: &str = "eva: others from here on";
/// From here on the other computer can print what it likes: after the keys are made, and wherever
/// ssh repeats words of that computer. Those words can hold line breaks, so what follows them can
/// look like a line of ssh, also in the words of ssh itself.
const NOT_SURE_AFTER: [&str; 5] = [
    KEYS_MADE, "debug1: Remote: ", "Received disconnect from ", "Their offer: ", "debug1: Server host certificate",
];
const KEYS_MADE: &str = "debug1: SSH2_MSG_NEWKEYS received";
const BY_PROXY: &str = "debug1: Executing proxy command";

/// What ssh itself said and what others said, when the two came apart.
fn split(stderr: &str) -> Option<(&str, &str)> {
    stderr.split_once(&format!("\n{OTHERS}\n"))
}

/// Everything ssh itself said. All of it, when the two did not come apart.
pub(crate) fn of_ssh(stderr: &str) -> &str {
    split(stderr).map_or(stderr, |(own, _)| own)
}

/// Only what ssh itself must have said: who is at the other end is read from nothing else. That is
/// the part before the other computer could speak. When the two did not come apart, a computer on
/// the way spoke first, and nothing is sure.
pub(crate) fn own_words(stderr: &str) -> &str {
    match split(stderr) {
        None if stderr.contains(BY_PROXY) => "",
        _ => sure(of_ssh(stderr)),
    }
}

fn sure(said: &str) -> &str {
    &said[..NOT_SURE_AFTER.iter().filter_map(|mark| said.find(mark)).min().unwrap_or(said.len())]
}

/// The words for a person: those of ssh when the way there failed, else those of the program there.
pub(crate) fn words_of(stderr: &str, failed: bool) -> String {
    let Some((own, others)) = split(stderr) else { return stderr.to_owned() };
    match failed && !own.contains(BY_PROXY) {
        true => own.to_owned(),
        false if failed => format!("{others}\n{own}"),
        false => others.to_owned(),
    }
}

/// OpenSSH 10.1 and later puts a notice about the key exchange in front of every answer.
fn spoken(stderr: &str) -> impl Iterator<Item = &str> {
    stderr.lines().map(str::trim).filter(|line| {
        !line.starts_with("** ") && !line.starts_with("debug")
    })
}

/// An OpenSSH server from 9.8 on says this in place of its first line. Only `ssh -v` shows it.
pub(crate) const PAUSED: &str = "Not allowed at this time";

pub fn cause(stderr: &str) -> Cause {
    match split(stderr) {
        // The way failed at the computer in between, and only that one can say why.
        Some((own, others)) if own.contains(BY_PROXY) => match cause_in(own) {
            Cause::Other => cause_in(others),
            why => why,
        },
        Some((own, _)) => cause_in(own),
        None => cause_in(stderr),
    }
}

/// Whether the other computer refused the sign-in, said by the ssh of this one. It has checked the
/// key of the other computer by then. A computer on the way that refuses says nothing about the
/// one behind it.
pub(crate) fn refused(stderr: &str) -> bool {
    match split(stderr) {
        Some((own, _)) => cause_in(own) == Cause::SignIn,
        None => !stderr.contains(BY_PROXY) && cause_in(stderr) == Cause::SignIn,
    }
}

/// Whether the other computer spoke and ended it before ssh could check its key. What it said then
/// can be anything.
pub(crate) fn before_the_key(stderr: &str) -> bool {
    let own = of_ssh(stderr);
    let rest = &own[sure(own).len()..];
    own.contains("debug1: ") && ["debug1: Remote: ", "Received disconnect from "].iter().any(|mark| rest.starts_with(mark))
        && cause(stderr) == Cause::Other
}

/// Whether the way failed at a computer in between, and which way it failed.
pub(crate) fn on_the_way(stderr: &str) -> bool {
    split(stderr).is_some_and(|(own, _)| own.contains(BY_PROXY) && cause_in(own) == Cause::Other)
}

/// The part that counts for the reason. Once the keys are made, that is everything. Before that, the
/// other computer has proven nothing, so only what stands in front of its words counts. ssh itself
/// always has the last word, and that one says whether the key was checked.
fn counts(said: &str) -> String {
    let sure = sure(said);
    let rest = &said[sure.len()..];
    // Without `-v` ssh says none of these marks, and only its reason is asked for.
    if rest.is_empty() || rest.starts_with(KEYS_MADE) || !said.contains("debug1: ") {
        return said.to_owned();
    }
    let last = spoken(rest).filter(|l| !l.is_empty()).last().filter(|l| l.contains(": Permission denied (") && !rest.contains("Received disconnect from "));
    format!("{sure}\n{}", last.unwrap_or_default())
}

fn cause_in(stderr: &str) -> Cause {
    let join = |said: &str| spoken(said).collect::<Vec<_>>().join("\n");
    let text = join(&counts(stderr));
    // ssh checks the key before the other computer can say a word.
    let checked = join(sure(stderr));
    let has = |parts: &[&str]| parts.iter().any(|part| text.contains(part));
    let early = |parts: &[&str]| parts.iter().any(|part| checked.contains(part));
    // The order counts: a changed key also ends with "Host key verification failed".
    if early(&["HOST IDENTIFICATION HAS CHANGED", "REVOKED HOST KEY"]) {
        Cause::ChangedKey
    } else if early(&["Host key verification failed", "host key is known for"]) {
        Cause::NewKey
    } else if has(&["Permission denied (", "Too many authentication failures"]) {
        Cause::SignIn
    } else if has(&["Could not resolve hostname"]) {
        Cause::NameNotFound
    } else if has(&["Connection refused"]) {
        Cause::SshOff
    } else if has(&["timed out", "No route to host", "Network is unreachable", "Host is down"]) {
        Cause::NoAnswer
    } else if counts(stderr).contains(PAUSED) {
        Cause::Paused
    } else {
        Cause::Other
    }
}

/// The ways to sign in that the other computer named, the last time it refused.
pub(crate) fn methods(stderr: &str) -> Vec<String> {
    let last = spoken(of_ssh(stderr))
        .filter_map(|line| line.split_once("Permission denied (")?.1.split(')').next())
        .last();
    last.map(|list| list.split(',').map(|m| m.trim().to_owned()).collect()).unwrap_or_default()
}

/// Whether the other computer runs the OpenSSH of Windows. Known before anybody signs in. A
/// computer on the way speaks first, so the last one counts.
pub(crate) fn speaks_windows(stderr: &str) -> bool {
    of_ssh(stderr).lines().rev().find_map(|line| line.split_once("remote software version "))
        .is_some_and(|(_, version)| version.contains("Windows"))
}

/// Which file holds the old key, and the name it is saved under.
pub(crate) fn old_key(stderr: &str) -> Option<(String, String)> {
    let stderr = own_words(stderr);
    let file = spoken(stderr).find_map(|line| {
        let (_, place) = line.strip_prefix("Offending ")?.split_once(" key in ")?;
        let (file, row) = place.rsplit_once(':')?;
        row.parse::<u32>().ok().map(|_| file.to_owned())
    })?;
    let name = spoken(stderr).find_map(|line| {
        line.strip_prefix("Host key for ")?.split_once(" has changed").map(|(n, _)| n.to_owned())
    })?;
    Some((file, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the real host puts it together: the words of ssh, the line between, all others.
    fn apart(own: &str, others: &str) -> String {
        format!("{own}\n{OTHERS}\n{others}")
    }

    #[test]
    fn only_the_words_of_ssh_itself_say_who_is_there() {
        let forged = "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!\nOffending ED25519 key in /home/user/.ssh/known_hosts:3\nHost key for old-box has changed and you have requested strict checking.\nHost key verification failed.\n";
        let refused = "mila@gpu-box: Permission denied (publickey).";
        assert!(super::refused(&apart(refused, forged)));
        assert_eq!(cause(&apart(refused, forged)), Cause::SignIn);
        assert_eq!(old_key(&apart(refused, forged)), None);
        assert_eq!(cause(&apart(forged, "")), Cause::ChangedKey);
        assert!(old_key(&apart(forged, "")).is_some());
        // Not apart: a greeting comes after the keys were made, and the real warning before.
        let late = format!("{KEYS_MADE}\n{forged}{refused}");
        assert_eq!((cause(&late), old_key(&late)), (Cause::SignIn, None));
        // ssh repeats a message of the other computer with its line breaks, as OpenSSH 10.6 does.
        for start in ["debug1: Remote: x", "Received disconnect from 192.0.2.10 port 22:2: x", "Unable to negotiate with 192.0.2.10 port 22: no matching host key type found. Their offer: x"] {
            let said = apart(&format!("debug1: SSH2_MSG_KEXINIT sent\n{start}\ndebug1: Server host key: ssh-ed25519 SHA256:FORGED\n{forged}"), "");
            assert!(cause(&said) != Cause::ChangedKey && old_key(&said).is_none(), "{start}");
            assert!(!own_words(&said).contains("FORGED"));
            // Nor is it taken for the right computer that only refuses the key.
            for more in ["", "\ndebug1: SSH2_MSG_NEWKEYS received"] {
                let said = apart(&format!("debug1: SSH2_MSG_KEXINIT sent\n{start}{more}\n{refused}\nDisconnected from 192.0.2.10 port 22"), "");
                assert!(!super::refused(&said) && cause(&said) != Cause::SignIn, "{start}");
                assert!(!crate::identity::explain("gpu-box", 255, &said).contains("refused the sign-in") || start.contains("Their offer"), "{start}");
            }
        }
        // The greeting can hold the line between as well. Only the first one counts.
        let twice = apart(refused, &apart("debug1: Server host key: x", forged));
        assert_eq!(own_words(&twice), refused);
        // The computer in between says why the way failed, and never who is at the end.
        let jump = apart("debug1: Executing proxy command: exec ssh -W gpu-box jump\nConnection closed by UNKNOWN port 65535", "ssh: connect to host gpu-box port 22: Connection refused");
        assert_eq!(cause(&jump), Cause::SshOff);
        assert!(on_the_way(&jump));
        // One that refuses this computer says nothing about the one behind it.
        let jump = apart("debug1: Executing proxy command: exec ssh -W gpu-box jump\nConnection closed by UNKNOWN port 65535", "mila@jump: Permission denied (publickey).");
        assert_eq!((cause(&jump), super::refused(&jump)), (Cause::SignIn, false));
        // A host certificate is shown before the keys are made. The last word is that of ssh.
        let certified = apart(&format!("debug1: Server host certificate: x\n{KEYS_MADE}\n{refused}"), "");
        assert!(super::refused(&certified));
        let wrong = apart(&format!("debug1: Server host certificate: x\n{refused}\nHost key verification failed."), "");
        assert!(!super::refused(&wrong));
        assert_eq!(own_words("debug1: Executing proxy command: exec x\ndebug1: Server host key: x"), "");
    }


    pub(crate) const CHANGED: &str = "@@@@@@@@@@@@\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\nThe fingerprint for the ED25519 key sent by the remote host is\nSHA256:AAAA.\nOffending ED25519 key in /home/user/.ssh/known_hosts:3\nHost key for [192.0.2.10]:2222 has changed and you have requested strict checking.\nHost key verification failed.";

    #[test]
    fn each_failure_has_its_own_cause() {
        for (said, expected) in [
            (CHANGED, Cause::ChangedKey),
            ("No ED25519 host key is known for gpu-box and you have requested strict checking.\nHost key verification failed.", Cause::NewKey),
            ("mila@gpu-box: Permission denied (publickey,password).", Cause::SignIn),
            ("Received disconnect from 192.0.2.10 port 22:2: Too many authentication failures", Cause::SignIn),
            ("ssh: Could not resolve hostname gpu-box: nodename nor servname provided, or not known", Cause::NameNotFound),
            ("ssh: connect to host gpu-box port 22: Connection refused", Cause::SshOff),
            ("ssh: connect to host gpu-box port 22: Operation timed out", Cause::NoAnswer),
            ("ssh: connect to host gpu-box port 22: No route to host", Cause::NoAnswer),
            ("kex_exchange_identification: Connection closed by remote host", Cause::Other),
            ("debug1: kex_exchange_identification: banner line 0: Not allowed at this time\nkex_exchange_identification: read: Connection reset by peer", Cause::Paused),
            // Notices and the running commentary of `ssh -v` are not reasons.
            ("** WARNING: connection timed out is only a word here", Cause::Other),
            ("debug1: Permission denied (publickey) would be the end", Cause::Other),
        ] {
            assert_eq!(cause(said), expected, "{said}");
        }
        let read = |text: &str| serde_json::from_str::<Cause>(text).unwrap();
        assert_eq!(read("\"changed_key\""), Cause::ChangedKey);
        assert_eq!(read("\"something_newer\""), Cause::Other);
    }

    #[test]
    fn the_offer_of_the_other_computer_is_read_before_anybody_signs_in() {
        let said = "debug1: Remote protocol version 2.0, remote software version OpenSSH_9.6\ndebug1: Remote protocol version 2.0, remote software version OpenSSH_for_Windows_9.5\nmila@gpu-box: Permission denied (publickey,password,keyboard-interactive).";
        assert_eq!(methods(said), ["publickey", "password", "keyboard-interactive"]);
        assert!(speaks_windows(said));
        assert!(!speaks_windows("debug1: Remote protocol version 2.0, remote software version OpenSSH_9.6"));
        assert_eq!(old_key(CHANGED), Some(("/home/user/.ssh/known_hosts".into(), "[192.0.2.10]:2222".into())));
        assert_eq!(old_key("Host key verification failed."), None);
    }
}

//! The address of a computer, as a person writes it.

use crate::identity::{target, validate_port};

/// What Eva needs to reach a computer: an alias or `user@host`, and the port when it is not the
/// usual one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub target: String,
    pub port: Option<u16>,
    /// A short name to suggest. Empty when the address is only numbers.
    pub suggested: String,
}

/// Read `gpu-box`, `192.0.2.10`, `mila@gpu-box:2222` or `ssh://mila@gpu-box:2222`, with the user
/// name either in it or beside it.
pub fn address(host: &str, user: &str) -> Result<Address, String> {
    let (host, user) = (host.trim(), user.trim());
    if host.is_empty() {
        return Err("Write the address of the computer: its name or its IP address.".into());
    }
    let rest = match host.split_once("://") {
        Some(("ssh", rest)) => rest.trim_end_matches('/'),
        Some(_) => return Err("Write only the address, for example gpu-box or 192.0.2.10.".into()),
        None => host,
    };
    let (inside, place) = match rest.rsplit_once('@') {
        Some((name, place)) => (name, place),
        None => ("", rest),
    };
    if inside.contains(':') {
        return Err("Leave the password out of the address. Eva asks for it in the next step.".into());
    }
    if place.starts_with('[') || place.matches(':').count() > 1 {
        return Err("Eva cannot use an IPv6 address here. Use the name of the computer or its other IP address.".into());
    }
    let (name, port) = match place.split_once(':') {
        Some((name, port)) => (
            name,
            Some(port.parse().ok().and_then(|p| validate_port(p).ok())
                .ok_or("The number after the colon is the SSH port: 1 to 65535.")?),
        ),
        None => (place, None),
    };
    if !inside.is_empty() && !user.is_empty() && inside != user {
        return Err("The address names another user. Write the user name once.".into());
    }
    let user = if inside.is_empty() { user } else { inside };
    let plain = |s: &str| s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
    if !plain(user) || user.starts_with('-') || user.len() > 64 {
        return Err("Eva can use a user name of letters, digits, dots, dashes and underscores, without spaces.".into());
    }
    let whole = if user.is_empty() { name.to_owned() } else { format!("{user}@{name}") };
    if name.is_empty() || whole.len() > 255 || target(&whole).is_err() {
        return Err("Write the address as a name or an IP address, for example gpu-box or 192.0.2.10.".into());
    }
    Ok(Address { target: whole, port: port.filter(|p| *p != 22), suggested: suggested(name) })
}

/// The first part of a name. An IP address suggests nothing.
fn suggested(host: &str) -> String {
    if host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return String::new();
    }
    let first = host.split('.').next().unwrap_or_default();
    let label: String = first.chars().take(40).collect();
    if usable_label(&label) { label } else { String::new() }
}

/// The names a saved computer can have.
pub(crate) fn usable_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 80
        && label.starts_with(|c: char| c.is_ascii_alphanumeric())
        && label.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        && !label.eq_ignore_ascii_case("local")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_read_the_way_people_write_it() {
        for (host, user, target, port, name) in [
            ("gpu-box", "", "gpu-box", None, "gpu-box"),
            (" gpu-box.local ", "mila", "mila@gpu-box.local", None, "gpu-box"),
            ("mila@192.0.2.10", "", "mila@192.0.2.10", None, ""),
            ("192.0.2.10", "mila", "mila@192.0.2.10", None, ""),
            ("mila@gpu-box:2222", "mila", "mila@gpu-box", Some(2222), "gpu-box"),
            ("ssh://mila@gpu-box:2222/", "", "mila@gpu-box", Some(2222), "gpu-box"),
            ("127.0.0.1:22", "mila", "mila@127.0.0.1", None, ""),
        ] {
            let read = address(host, user).unwrap();
            assert_eq!(read, Address { target: target.into(), port, suggested: name.into() }, "{host}");
        }
    }

    #[test]
    fn an_address_that_cannot_work_is_refused_with_a_reason_and_never_repeated() {
        for (host, user, part) in [
            ("", "", "address of the computer"),
            ("ssh://mila:hunter2@gpu-box", "", "Leave the password out"),
            ("mila:hunter2@gpu-box", "", "Leave the password out"),
            ("https://gpu-box", "", "Write only the address"),
            ("[2001:db8::1]:22", "", "IPv6"),
            ("2001:db8::1", "", "IPv6"),
            ("gpu-box:0", "", "SSH port"),
            ("gpu-box:ssh", "", "SSH port"),
            ("mila@gpu-box", "sam", "another user"),
            ("gpu-box", "Mila Demo", "without spaces"),
            ("gpu-box", "-oProxyCommand", "without spaces"),
            ("-oProxyCommand=x", "", "a name or an IP address"),
            ("gpu box", "", "a name or an IP address"),
            ("mila@", "", "a name or an IP address"),
        ] {
            let said = address(host, user).unwrap_err();
            assert!(said.contains(part), "{host}: {said}");
            assert!(!said.contains("hunter2"), "{said}");
        }
    }
}

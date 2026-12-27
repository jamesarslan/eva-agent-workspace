//! Computers this person already has names for: in the SSH settings and in Tailscale. Nothing
//! here looks around in the network.

use std::path::Path;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::host::MachineHost;
use crate::identity::target;
use crate::Machines;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    pub name: String,
    /// What to write into the address field.
    pub address: String,
    /// `ssh` or `tailscale`.
    pub from: &'static str,
    /// The address behind an SSH name, or the system Tailscale names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub online: Option<bool>,
}

const MOST: usize = 60;

/// Places that take a sign-in by SSH and are no computers to work on.
const CODE_HOSTS: &[&str] = &[
    "github.com", "gitlab.com", "bitbucket.org", "codeberg.org", "ssh.dev.azure.com", "git.sr.ht",
];

/// The names in an SSH settings file: only whole ones, no patterns.
fn ssh_names(settings: &str) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();
    let mut here = 0..0;
    for line in settings.lines() {
        let line = line.trim();
        let (key, value) = line.split_once(|c: char| c.is_whitespace() || c == '=').unwrap_or((line, ""));
        let value = value.trim_start_matches(|c: char| c.is_whitespace() || c == '=').trim();
        if key.eq_ignore_ascii_case("host") {
            let start = found.len();
            found.extend(value.split_whitespace().map(|n| n.trim_matches('"'))
                .filter(|name| target(name).is_ok() && !name.contains('@'))
                .map(|name| Found {
                    name: name.into(), address: name.into(), from: "ssh", detail: None, online: None,
                }));
            here = start..found.len();
        } else if key.eq_ignore_ascii_case("match") {
            here = 0..0;
        } else if key.eq_ignore_ascii_case("hostname") {
            for one in &mut found[here.clone()] {
                one.detail.get_or_insert_with(|| value.trim_matches('"').chars().take(120).collect());
            }
        }
    }
    found.retain(|one| {
        let place = one.detail.as_deref().unwrap_or(&one.name);
        !CODE_HOSTS.iter().any(|h| place.eq_ignore_ascii_case(h) || place.to_ascii_lowercase().ends_with(&format!(".{h}")))
    });
    found
}

/// The other computers in `tailscale status --json`, without phones and tablets.
fn tailscale_names(status: &Value) -> Vec<Found> {
    let named = status["CurrentTailnet"]["MagicDNSEnabled"].as_bool().unwrap_or(false);
    let peers = status["Peer"].as_object().into_iter().flatten();
    let mut found: Vec<Found> = peers.filter_map(|(_, peer)| {
        let system = peer["OS"].as_str().unwrap_or_default();
        if ["ios", "ipados", "android", "tvos"].iter().any(|s| system.eq_ignore_ascii_case(s)) {
            return None;
        }
        let dns = peer["DNSName"].as_str().unwrap_or_default().trim_end_matches('.');
        let number = peer["TailscaleIPs"].as_array().into_iter().flatten()
            .filter_map(Value::as_str).find(|ip| !ip.contains(':'));
        let address = if named && !dns.is_empty() { dns } else { number? };
        target(address).ok()?;
        let name = dns.split('.').next().filter(|n| !n.is_empty()).or(peer["HostName"].as_str())?;
        Some(Found {
            name: name.chars().filter(|c| !c.is_control()).take(80).collect(),
            address: address.into(),
            from: "tailscale",
            detail: Some(match system {
                "macOS" | "linux" | "windows" => match system {
                    "linux" => "Linux",
                    "windows" => "Windows",
                    other => other,
                },
                _ => return None,
            }.into()),
            online: peer["Online"].as_bool(),
        })
    }).collect();
    found.sort_by(|a, b| (b.online, &a.name).cmp(&(a.online, &b.name)));
    found
}

/// Where the Tailscale command is. A program that starts with the computer has a short PATH, and
/// the Mac app brings its command inside. The word before it keeps the app from opening a window.
fn tailscale_commands() -> Vec<Vec<String>> {
    let line = |parts: &[&str]| parts.iter().map(|p| (*p).to_owned()).chain(["status".into(), "--json".into()]).collect();
    let mut commands = vec![line(&["tailscale"])];
    if cfg!(target_os = "macos") {
        for place in ["/usr/local/bin/tailscale", "/opt/homebrew/bin/tailscale"] {
            commands.push(line(&[place]));
        }
        commands.push(line(&[
            "/usr/bin/env", "TAILSCALE_BE_CLI=1", "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        ]));
    }
    commands
}

impl<H: MachineHost> Machines<H> {
    /// Names from the person's SSH settings and from Tailscale, when it is installed. Computers
    /// that are saved already are left out.
    pub fn look(&self, home: &Path) -> Vec<Found> {
        let ssh = home.join(".ssh");
        let mut found = Vec::new();
        let read = |path: &Path| self.host.read_file(path).ok()
            .map(|b| String::from_utf8_lossy(&b[..b.len().min(256 * 1024)]).into_owned());
        if let Some(settings) = read(&ssh.join("config")) {
            found.extend(ssh_names(&settings));
            for line in settings.lines() {
                let mut words = line.split_whitespace();
                if !words.next().is_some_and(|w| w.eq_ignore_ascii_case("include")) {
                    continue;
                }
                for file in words.map(|w| w.trim_matches('"')).filter(|w| !w.contains(['*', '?', '['])) {
                    let path = match file.strip_prefix("~/") {
                        Some(rest) => home.join(rest),
                        None => ssh.join(file),
                    };
                    found.extend(read(&path).map(|s| ssh_names(&s)).unwrap_or_default());
                }
            }
        }
        for command in tailscale_commands() {
            // Without this check a missing app would be started through `env` for nothing.
            let program = command.iter().find(|p| p.starts_with('/') && !p.ends_with("/env"));
            if program.is_some_and(|p| !self.host.file_exists(Path::new(p))) {
                continue;
            }
            let Ok(out) = self.host.run_capped(&command, None, Duration::from_secs(6), 4 * 1024 * 1024) else {
                continue;
            };
            if let Ok(status) = serde_json::from_slice::<Value>(&out.stdout) {
                found.extend(tailscale_names(&status));
                break;
            }
        }
        let saved: Vec<String> = self.labels().into_keys()
            .map(|t| t.rsplit('@').next().unwrap_or_default().to_lowercase()).collect();
        let mut seen = std::collections::BTreeSet::new();
        found.retain(|one| {
            let address = one.address.to_lowercase();
            !saved.contains(&address) && seen.insert(address)
        });
        found.truncate(MOST);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{CommandError, CommandOutput};
    use crate::tests::FakeHost;
    use serde_json::json;

    const SETTINGS: &str = "\
# a comment
Host gpu-box  studio
    HostName 192.0.2.10
    User mila
Host *.example.com !bad ?x *
    User sam
host=\"portable\"
Match host other
    HostName 192.0.2.99
Host github.com
    IdentityFile ~/.ssh/id_code
Host work-code
    HostName github.com
Include extra
Include config.d/*
";

    fn status() -> Value {
        json!({
            "CurrentTailnet": {"MagicDNSEnabled": true},
            "Self": {"DNSName": "this.example.ts.net.", "OS": "macOS", "TailscaleIPs": ["100.64.0.1"]},
            "Peer": {
                "a": {"HostName": "Render Box", "DNSName": "render.example.ts.net.", "OS": "windows", "Online": false, "TailscaleIPs": ["100.64.0.2"]},
                "b": {"HostName": "gpu", "DNSName": "gpu.example.ts.net.", "OS": "linux", "Online": true, "TailscaleIPs": ["fd7a::3", "100.64.0.3"]},
                "c": {"HostName": "phone", "DNSName": "phone.example.ts.net.", "OS": "iOS", "Online": true, "TailscaleIPs": ["100.64.0.4"]},
            }
        })
    }

    #[test]
    fn only_whole_names_from_the_ssh_settings_are_offered() {
        let names: Vec<_> = ssh_names(SETTINGS).into_iter().map(|f| (f.name, f.detail)).collect();
        let at = Some("192.0.2.10".to_owned());
        assert_eq!(names, [("gpu-box".into(), at.clone()), ("studio".into(), at), ("portable".into(), None)]);
    }

    #[test]
    fn tailscale_offers_computers_and_no_phones() {
        let found = tailscale_names(&status());
        let short: Vec<_> = found.iter().map(|f| (f.name.as_str(), f.address.as_str(), f.detail.as_deref(), f.online)).collect();
        assert_eq!(short, [
            ("gpu", "gpu.example.ts.net", Some("Linux"), Some(true)),
            ("render", "render.example.ts.net", Some("Windows"), Some(false)),
        ]);
        let mut numbers = status();
        numbers["CurrentTailnet"]["MagicDNSEnabled"] = json!(false);
        assert_eq!(tailscale_names(&numbers)[0].address, "100.64.0.3");
        assert!(tailscale_names(&json!({"BackendState": "Stopped"})).is_empty());
    }

    #[test]
    fn looking_reads_two_lists_and_starts_nothing_in_the_network() {
        let home = Path::new("/home/user");
        let m = Machines::new("/fake-data", FakeHost::new());
        m.host().write_raw(&home.join(".ssh/config"), SETTINGS.as_bytes());
        m.host().write_raw(&home.join(".ssh/extra"), b"Host attic\n");
        m.save("Portable", "mila@portable").unwrap();
        m.host().push_run(Ok(CommandOutput {
            exit_code: 0, stdout: status().to_string().into_bytes(), stderr: Vec::new(),
        }));
        let names: Vec<_> = m.look(home).into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["gpu-box", "studio", "attic", "gpu", "render"]);
        let ran: Vec<_> = m.host().commands().into_iter().map(|c| c.argv).collect();
        assert_eq!(ran, [["tailscale", "status", "--json"]]);

        // Neither of the two is there.
        let empty = Machines::new("/fake-data", FakeHost::new());
        empty.host().push_run(Err(CommandError::NotFound));
        assert!(empty.look(home).is_empty());
    }
}

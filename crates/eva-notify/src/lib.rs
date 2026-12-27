//! One short desktop notification: from the Eva app on macOS, and through what the operating
//! system already has elsewhere (`notify-send` on Linux, PowerShell on Windows, and `osascript`
//! on a Mac without the app). Nothing is installed and nothing leaves the computer.
#![forbid(unsafe_code)]

pub mod app;
mod linux;
mod mac;
mod windows;

use std::process::{Command, Stdio};

/// Longest title and text shown. Desktops cut longer ones anyway.
const MAX_TITLE: usize = 60;
const MAX_BODY: usize = 180;

/// What to tell the person, and the page of Eva that a click on it opens.
#[derive(Clone, Copy, Debug)]
pub struct Message<'a> {
    pub title: &'a str,
    pub text: &'a str,
    /// The whole address, for example `http://127.0.0.1:4310/#/routines`. See [`link`].
    pub link: &'a str,
}

/// The address of a page (`#/...`) of the Eva that listens on `bind`.
/// It never holds a token: the page asks for the sign-in when it needs one.
pub fn link(bind: &str, page: &str) -> String {
    let port = bind.rsplit_once(':').map_or(bind, |(_, port)| port);
    let page: String = page.chars().filter(|c| c.is_ascii_alphanumeric() || "#/?=&%-_.~".contains(*c)).collect();
    format!("http://127.0.0.1:{port}/{page}")
}

/// The program that shows a notification on one operating system.
/// The words travel as arguments or variables, never inside a script.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Notice {
    program: String,
    args: Vec<String>,
    env: Vec<(&'static str, String)>,
}

/// One line without control characters, cut at `max` characters.
fn line(text: &str, max: usize) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.chars().count() <= max {
        return words;
    }
    let cut: String = words.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

/// How to show a notification on `os` (a `std::env::consts::OS` value).
fn notice(os: &str, message: &Message) -> Option<Notice> {
    let (title, text) = (line(message.title, MAX_TITLE), line(message.text, MAX_BODY));
    match os {
        "macos" => Some(mac::notice(title, text, message.link)),
        "linux" => Some(linux::notice(title, text, message.link)),
        "windows" => Some(windows::notice(title, text, message.link)),
        _ => None,
    }
}

/// Show it and wait for the small program to finish. Call this from a background thread.
pub fn show(message: &Message) -> Result<(), String> {
    if let Some(shown) = mac::by_app(message) {
        return shown;
    }
    if cfg!(target_os = "linux") {
        return linux::show(message);
    }
    let n = notice(std::env::consts::OS, message)
        .ok_or("This computer has no notifications Eva can use.")?;
    let status = Command::new(&n.program)
        .args(&n.args)
        .envs(n.env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("{} could not start: {e}", n.program))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("{} did not show the notification.", n.program))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_never_become_part_of_a_script() {
        let trick = "\" & (do shell script \"id\") & \"\n$(id) `id`";
        for os in ["macos", "linux", "windows"] {
            let n = notice(os, &Message { title: "--help", text: trick, link: "http://127.0.0.1:4310/#/routines" }).unwrap();
            let words = line(trick, MAX_BODY);
            let holders = n.args.iter().filter(|a| a.contains("do shell")).count()
                + n.env.iter().filter(|(_, v)| v.contains("do shell")).count();
            assert_eq!(holders, 1, "{os}");
            assert!(n.args.iter().any(|a| a.starts_with(&words)) || n.env.iter().any(|(_, v)| *v == words), "{os}");
            if os != "windows" {
                let dashes = n.args.iter().position(|a| a == "--").unwrap();
                assert_eq!(n.args[dashes + 1], "--help", "{os}");
            }
        }
        assert_eq!(notice("plan9", &Message { title: "a", text: "b", link: "" }), None);
    }

    #[test]
    fn long_text_is_cut_to_one_line() {
        let shown = line(&"many words\n\t".repeat(80), MAX_BODY);
        assert!(shown.chars().count() <= MAX_BODY && shown.ends_with('…'));
        assert!(!shown.contains('\n'));
        assert_eq!(line("  Call the   dentist ", MAX_BODY), "Call the dentist");
    }

    #[test]
    fn a_link_leads_to_this_computer_only() {
        assert_eq!(link("0.0.0.0:4310", "#/routines?routine=r-1"), "http://127.0.0.1:4310/#/routines?routine=r-1");
        assert_eq!(link("[::1]:4390", "#/chat\" & calc\n"), "http://127.0.0.1:4390/#/chat&calc");
    }
}

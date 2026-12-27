//! Setting Eva up on the first start (`eva open --start`, which the menu entry of a package runs)
//! and opening local windows with a fresh one-time sign-in link.

use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

use crate::phone_cmd::{str_of, PhoneApi, RealApi, ADDRESSES_PATH, PAIR_PATH};

/// Run `eva setup` with its usual answers. `usual_folder` is false for a second Eva in a folder
/// of its own: that one does not start with the computer unless the person asks for it.
pub(crate) fn set_up(data_dir: &Path, usual_folder: bool) -> Result<(), String> {
    let eva = std::env::current_exe().map_err(|e| format!("Eva could not find her own program: {e}"))?;
    let mut setup = Command::new(eva);
    setup.args(["setup", "--yes", "--json"]).env("EVA_HOME", data_dir).stdin(Stdio::null());
    if !usual_folder {
        setup.arg("--no-autostart");
    }
    let out = setup.output().map_err(|e| format!("Eva could not be set up: {e}"))?;
    // A step such as starting with the computer may fail where there is no service manager. Eva
    // works without it, and her settings page says what is off.
    if eva_setup::is_new(data_dir) {
        return Err(why(&String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr)));
    }
    eva_setup::expect_first_open(data_dir);
    Ok(())
}

fn why(answer: &str, error: &str) -> String {
    let answer: Value = serde_json::from_str(answer).unwrap_or(Value::Null);
    let failed = answer["report"]["results"].as_array().into_iter().flatten().find(|step| step["outcome"] == "failed");
    let reason = failed.map(|step| str_of(step, "detail")).or_else(|| answer["error"].as_str()).unwrap_or(error.trim());
    format!("Eva could not be set up. {reason}")
}

/// What to open: on this computer (loopback) and when a person ran the command, the address with a
/// fresh one-time sign-in link, carrying `page` along. A program that Eva started, or an address
/// beyond loopback, gets the plain page with no code.
pub(crate) fn address(data_dir: &Path, start: &str, page: &str) -> String {
    if crate::asking_off::started_by_eva() || !can_ask_daemon(data_dir) {
        return format!("{start}{page}");
    }
    address_with(&RealApi::of(data_dir.to_path_buf()), data_dir, start, page, false)
}

/// `RealApi` reaches the daemon over the local socket or with `secrets.env`. Without either it
/// cannot ask for a code, so skip an extra health probe.
fn can_ask_daemon(data_dir: &Path) -> bool {
    crate::project_cmd::socket_of(data_dir).is_some()
        || data_dir.join(eva_setup::TOKEN_FILE_NAME).is_file()
}

pub(crate) fn address_with(
    api: &dyn PhoneApi,
    data_dir: &Path,
    start: &str,
    page: &str,
    started_by_eva: bool,
) -> String {
    if !started_by_eva && eva_pair::is_loopback_url(start) {
        // An address that the person saved for phones stays saved.
        let saved = eva_pair::load_saved_urls(data_dir);
        if let Some(link) = one_time_link_to(api, start, page, &saved) {
            eva_setup::first_open_done(data_dir);
            return link;
        }
    }
    format!("{start}{page}")
}

/// The daemon makes a link for each address another device can use. This browser is on the same
/// computer, so its address is named here and forgotten again: a phone could not use it.
pub(crate) fn one_time_link(api: &dyn PhoneApi, start: &str) -> Option<String> {
    one_time_link_to(api, start, "", &[])
}

pub(crate) fn one_time_link_to(api: &dyn PhoneApi, start: &str, page: &str, saved: &[String]) -> Option<String> {
    let here = eva_pair::validate_url(start.strip_suffix("/app/")?).ok()?;
    let answer = api.call("POST", PAIR_PATH, Some(&json!({ "for": "browser", "urls": [here] }))).ok()?;
    if !saved.contains(&here) {
        let _ = api.call("DELETE", ADDRESSES_PATH, Some(&json!({ "url": here })));
    }
    let code = str_of(&answer, "code");
    (!code.is_empty()).then(|| eva_pair::browser_link_to(&here, code, page))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon_client::DaemonError;
    use std::cell::{Cell, RefCell};

    struct Daemon {
        calls: RefCell<Vec<String>>,
        next: Cell<u32>,
    }

    impl Daemon {
        fn new() -> Self {
            Self {
                calls: RefCell::default(),
                next: Cell::new(0),
            }
        }
    }

    impl PhoneApi for Daemon {
        fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, DaemonError> {
            self.calls.borrow_mut().push(format!("{method} {path} {}", body.unwrap_or(&Value::Null)));
            let n = if method == "POST" {
                let n = self.next.get() + 1;
                self.next.set(n);
                n
            } else {
                self.next.get()
            };
            Ok(json!({ "code": format!("{n:032x}") }))
        }
    }

    #[test]
    fn the_first_window_signs_itself_in_and_leaves_no_address_for_phones() {
        let daemon = Daemon::new();
        let link = one_time_link(&daemon, "http://127.0.0.1:4310/app/").unwrap();
        assert!(link.starts_with("http://127.0.0.1:4310/app/#pair="), "{link}");
        assert_eq!(
            daemon.calls.take(),
            [
                r#"POST /api/local/phone/pair {"for":"browser","urls":["http://127.0.0.1:4310"]}"#,
                r#"DELETE /api/local/phone/addresses {"url":"http://127.0.0.1:4310"}"#,
            ]
        );
    }

    #[test]
    fn every_later_open_on_loopback_gets_a_fresh_link_and_keeps_the_page() {
        let dir = tempfile::tempdir().unwrap();
        // Existing install: no first-open marker.
        assert!(!eva_setup::first_open_is_due(dir.path()));
        let daemon = Daemon::new();

        let first = address_with(&daemon, dir.path(), "http://127.0.0.1:4310/app/", "", false);
        assert_eq!(
            first,
            "http://127.0.0.1:4310/app/#pair=00000000000000000000000000000001"
        );
        let second = address_with(
            &daemon,
            dir.path(),
            "http://127.0.0.1:4310/app/",
            "#/routines?routine=r-1",
            false,
        );
        assert_eq!(
            second,
            "http://127.0.0.1:4310/app/#pair=00000000000000000000000000000002&go=%23%2Froutines%3Froutine%3Dr-1"
        );
        assert_ne!(first, second);

        // IPv6 loopback gets a code too, and clears a pending first-open marker.
        eva_setup::expect_first_open(dir.path());
        let v6 = address_with(&daemon, dir.path(), "http://[::1]:4310/app/", "", false);
        assert_eq!(
            v6,
            "http://[::1]:4310/app/#pair=00000000000000000000000000000003"
        );
        assert!(!eva_setup::first_open_is_due(dir.path()));

        // An address beyond loopback never asks for a code.
        daemon.calls.borrow_mut().clear();
        assert_eq!(
            address_with(&daemon, dir.path(), "http://192.168.1.20:4310/app/", "#/routines", false),
            "http://192.168.1.20:4310/app/#/routines"
        );
        assert!(daemon.calls.borrow().is_empty());
    }

    #[test]
    fn a_program_started_by_eva_gets_no_sign_in_code() {
        let dir = tempfile::tempdir().unwrap();
        eva_setup::expect_first_open(dir.path());
        let daemon = Daemon::new();
        assert_eq!(
            address_with(&daemon, dir.path(), "http://127.0.0.1:4310/app/", "#/routines", true),
            "http://127.0.0.1:4310/app/#/routines"
        );
        assert_eq!(
            address_with(&daemon, dir.path(), "http://127.0.0.1:4310/app/", "", true),
            "http://127.0.0.1:4310/app/"
        );
        assert!(daemon.calls.borrow().is_empty(), "the daemon is never asked");
        assert!(eva_setup::first_open_is_due(dir.path()));
    }

    #[test]
    fn a_failed_setup_says_which_step_failed() {
        let answer = json!({ "report": { "results": [
            { "outcome": "applied", "detail": "Fine." },
            { "outcome": "failed", "detail": "The folder cannot be written." },
        ] } });
        assert_eq!(why(&answer.to_string(), ""), "Eva could not be set up. The folder cannot be written.");
        assert_eq!(why("", "no space left\n"), "Eva could not be set up. no space left");
    }
}

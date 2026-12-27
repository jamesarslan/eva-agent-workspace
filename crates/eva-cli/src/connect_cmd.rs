//! `eva connect`: connect a browser on another computer with a one-time link.
//!
//! ```text
//! eva connect                     show the link and the code, then wait until a browser connects
//! eva connect --url <https://…>   also offer this address (repeatable; remembered for next time)
//! eva connect --no-wait           print the link and the code and exit
//! ```
//!
//! The command asks the running daemon for the same kind of one-time code `eva phone` shows
//! (over the owner-only local socket when it is there, else over HTTP with this install's
//! token), made for a browser. It prints one link per address this computer can be reached at,
//! with the code after the `#`, and the code by itself to paste into the sign-in page. Neither
//! is the sign-in token, and the token is never printed.

use std::io::{self, Write};
use std::process::ExitCode;
use std::time::Duration;

use clap::Args;
use serde_json::{json, Value};

use crate::phone_cmd::{
    fail, labelled_line, plain_error, str_of, wait_for_claim, Look, Pause, PhoneApi, RealApi,
    RealPause, WaitWords, PAIR_PATH,
};

#[derive(Args)]
pub(crate) struct ConnectArgs {
    /// Also offer this address, like https://eva.example.com (repeatable; remembered for next time).
    #[arg(long = "url", value_name = "URL")]
    pub(crate) urls: Vec<String>,

    /// Print the link and the code and exit instead of waiting for the browser.
    #[arg(long)]
    pub(crate) no_wait: bool,
}

const TOO_OLD: &str =
    "This Eva is too old for `eva connect`. Update Eva (`eva update`) and start it again.";
const STARTED_BY_EVA: &str = "Connecting a browser hands it the sign-in token, so it needs a person at this computer. Open a terminal yourself and run: eva connect";
const NO_ADDRESS: &str = "Eva found no address that another computer can use, so no code was made. If Eva is reachable at an https address, run `eva connect --url https://eva.example.com`.";
const STOPPED: &str = "The code stopped working: it was cancelled, a newer code replaced it, or wrong codes were tried too often. Run `eva connect` again.";

/// Said instead of the daemon's own notes, which talk about a phone.
fn loopback_only(bind: &str) -> String {
    format!(
        "Eva only listens on this computer ({bind}), so another computer cannot reach it yet. To open Eva on this computer, run `eva open`. For another computer, run `eva serve lan --apply` and restart Eva (`eva service restart`), then run `eva connect` again."
    )
}

fn wait_words(kind: Option<&'static str>) -> WaitWords {
    WaitWords {
        kind,
        device: "The browser",
        interrupted: "Stopped waiting. The link and the code no longer work.",
        expired: "The link and the code ran out. Run `eva connect` again.",
        stopped: STOPPED,
        too_old: TOO_OLD,
    }
}

pub(crate) fn run_connect(args: ConnectArgs, json: bool) -> io::Result<ExitCode> {
    let api = RealApi::new();
    let look = Look { color: false, json };
    let pause = RealPause::new(!args.no_wait && !json);
    let started_by_eva = crate::asking_off::started_by_eva();
    let mut out = io::stdout().lock();
    let mut err = io::stderr();
    run_connect_with(&api, &pause, args, look, started_by_eva, &mut out, &mut err)
}

pub(crate) fn run_connect_with(
    api: &dyn PhoneApi,
    pause: &dyn Pause,
    args: ConnectArgs,
    look: Look,
    started_by_eva: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode> {
    if started_by_eva {
        return fail(err, look, STARTED_BY_EVA, 2, out);
    }
    let mut urls = Vec::new();
    for raw in &args.urls {
        match eva_pair::validate_url(raw) {
            Ok(u) => urls.push(u),
            Err(msg) => return fail(err, look, &msg, 2, out),
        }
    }
    // What the daemon remembered before, so a new browser can be told apart.
    let before = match api.call("GET", PAIR_PATH, None) {
        Ok(v) => v.get("last_claim").cloned().unwrap_or(Value::Null),
        Err(e) => return fail(err, look, &plain_error(&e, TOO_OLD), 1, out),
    };
    let mut body = json!({ "for": "browser" });
    if !urls.is_empty() {
        body["urls"] = json!(urls);
    }
    let started = match api.call("POST", PAIR_PATH, Some(&body)) {
        Ok(v) => v,
        Err(e) => return fail(err, look, &plain_error(&e, TOO_OLD), 1, out),
    };

    let listening = started.get("listening").cloned().unwrap_or(Value::Null);
    let code = str_of(&started, "code");
    if code.is_empty() {
        let only_here = listening.get("loopback_only").and_then(Value::as_bool) == Some(true);
        let msg = if only_here {
            loopback_only(str_of(&listening, "bind"))
        } else {
            NO_ADDRESS.to_string()
        };
        return fail(err, look, &msg, 2, out);
    }
    // One link per address, made here from the addresses and the code, so an Eva that does not
    // list the links itself still works.
    let addresses: Vec<&str> = started
        .get("urls")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let links: Vec<(&str, String)> = addresses
        .iter()
        .map(|u| (*u, eva_pair::browser_link(u, code)))
        .collect();
    let ttl = started
        .get("ttl_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(600);

    if look.json {
        let shown = json!({
            "code": code,
            "links": links
                .iter()
                .map(|(u, link)| json!({ "url": link, "kind": eva_pair::classify_url(u).id() }))
                .collect::<Vec<_>>(),
            "expires_at": started.get("expires_at"),
            "ttl_seconds": ttl,
            "listening": listening,
        });
        writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&shown).unwrap_or_default()
        )?;
        return Ok(ExitCode::SUCCESS);
    }

    let minutes = ttl.div_ceil(60).max(1);
    let minutes = format!("{minutes} minute{}", if minutes == 1 { "" } else { "s" });
    if links.is_empty() {
        writeln!(
            out,
            "Eva found no address for this computer that another computer can use."
        )?;
        writeln!(
            out,
            "Open Eva in the browser on your other computer, at the address you normally use, and paste this code into the sign-in box:"
        )?;
        writeln!(out, "  {code}")?;
        writeln!(out)?;
        writeln!(
            out,
            "The code works once and for {minutes}. Anyone who has it in that time can sign in."
        )?;
    } else {
        if links.len() == 1 {
            writeln!(out, "Open this link in the browser on your other computer:")?;
        } else {
            writeln!(
                out,
                "Open one of these links in the browser on your other computer:"
            )?;
        }
        writeln!(out)?;
        for (u, link) in &links {
            writeln!(out, "{}", labelled_line(u, link))?;
        }
        writeln!(out)?;
        writeln!(
            out,
            "Or open Eva in that browser and paste this code into the sign-in box:"
        )?;
        writeln!(out, "  {code}")?;
        writeln!(out)?;
        writeln!(
            out,
            "The link and the code work once and for {minutes}. Anyone who has them in that time can sign in."
        )?;
    }
    // Of the daemon's notes only this one is not about a phone.
    let plain_http = started
        .get("notes")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|n| n.as_str() == Some(eva_pair::HTTP_NOTE)));
    if plain_http {
        writeln!(out, "{}", eva_pair::HTTP_NOTE)?;
    }
    if args.no_wait {
        return Ok(ExitCode::SUCCESS);
    }
    writeln!(
        out,
        "Waiting for the browser to connect (press Ctrl-C to stop)..."
    )?;
    out.flush()?;
    // An Eva that knows about browsers says so in its answer, and then only a browser ends the
    // wait. An older one made a plain code and does not say what connected, so any claim does.
    let kind = (str_of(&started, "for") == "browser").then_some("browser");
    wait_for_claim(
        api,
        pause,
        &before,
        Duration::from_secs(ttl),
        &wait_words(kind),
        out,
        err,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon_client::DaemonError;
    use crate::phone_cmd::fakes::{FakeApi, FakePause};

    const TOKEN: &str = "demo-sign-in-token-0123456789";
    const CODE: &str = "0123456789abcdef0123456789abcdef";
    const TWO: [&str; 2] = ["http://192.168.1.20:4310", "http://100.64.0.10:4310"];

    fn args(urls: &[&str]) -> ConnectArgs {
        ConnectArgs {
            urls: urls.iter().map(|s| s.to_string()).collect(),
            no_wait: false,
        }
    }

    fn plain() -> Look {
        Look {
            color: false,
            json: false,
        }
    }

    /// The daemon's status; `claim` is the last device and its kind (`None` for an older Eva).
    fn status(waiting_for: Option<&str>, claim: Option<(&str, Option<&str>)>) -> Value {
        let mut v = json!({
            "waiting": waiting_for.is_some(),
            "expires_at": waiting_for.map(|_| "2026-12-05T12:10:00Z"),
            "waiting_for": waiting_for,
            "last_claim": claim.map(|(device, kind)| {
                let mut c = json!({ "device_name": device, "at": "2026-12-05T12:01:00Z" });
                if let Some(kind) = kind {
                    c["kind"] = json!(kind);
                }
                c
            }),
            "saved_urls": [],
        });
        if waiting_for == Some("old") {
            // An older Eva: a code waits, and nothing says for what.
            v.as_object_mut().unwrap().remove("waiting_for");
        }
        v
    }

    /// What a daemon that knows about browsers answers to the start.
    fn started(urls: &[&str]) -> Value {
        let urls: Vec<String> = urls.iter().map(|s| s.to_string()).collect();
        let http = urls.iter().any(|u| u.starts_with("http://192.168."));
        json!({
            "code": CODE,
            "for": "browser",
            "browser_links": urls
                .iter()
                .map(|u| json!({ "url": eva_pair::browser_link(u, CODE), "kind": eva_pair::classify_url(u).id() }))
                .collect::<Vec<_>>(),
            "link": if urls.is_empty() { Value::Null } else { json!(eva_pair::build_link("studio", &urls, CODE)) },
            "urls": urls,
            "name": "studio",
            "expires_at": "2026-12-05T12:10:00Z",
            "ttl_seconds": 600,
            "qr_svg": "<svg/>",
            "listening": { "bind": "0.0.0.0:4310", "loopback_only": false },
            "notes": if http { json!([eva_pair::HTTP_NOTE]) } else { json!([]) },
            // A daemon must never send this here; if one did, it is still not printed.
            "token": TOKEN,
        })
    }

    struct Run {
        code: ExitCode,
        out: String,
        err: String,
    }

    fn run(api: &FakeApi, pause: &FakePause, a: ConnectArgs, look: Look) -> Run {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_connect_with(api, pause, a, look, false, &mut out, &mut err).unwrap();
        Run {
            code,
            out: String::from_utf8(out).unwrap(),
            err: String::from_utf8(err).unwrap(),
        }
    }

    #[test]
    fn prints_one_link_per_address_and_waits_until_the_browser_connects() {
        let api = FakeApi::with(vec![
            Ok(status(None, None)),
            Ok(started(&TWO)),
            Ok(status(Some("browser"), None)),
            Ok(status(None, Some(("Firefox on Linux", Some("browser"))))),
        ]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::SUCCESS, "{}{}", r.out, r.err);
        assert_eq!(
            r.out,
            format!(
                "\
Open one of these links in the browser on your other computer:

  Same network  http://192.168.1.20:4310/app/#pair={CODE}
  VPN           http://100.64.0.10:4310/app/#pair={CODE}

Or open Eva in that browser and paste this code into the sign-in box:
  {CODE}

The link and the code work once and for 10 minutes. Anyone who has them in that time can sign in.
Plain http:// on the home network is not encrypted. Use it only on a network you trust.
Waiting for the browser to connect (press Ctrl-C to stop)...
✓ Firefox on Linux is connected.
"
            )
        );
        assert!(r.err.is_empty());
        assert!(!r.out.contains(TOKEN) && !r.out.contains("eva://"));

        let calls = api.calls.borrow();
        assert_eq!(
            (calls[0].0.as_str(), calls[0].1.as_str()),
            ("GET", PAIR_PATH)
        );
        assert_eq!(
            (calls[1].0.as_str(), calls[1].1.as_str()),
            ("POST", PAIR_PATH)
        );
        assert_eq!(calls[1].2, Some(json!({ "for": "browser" })));
        assert_eq!(calls.len(), 4);
        drop(calls);

        // One address: one link, no plain-http note for an https address, and `--url` is
        // checked, written one way and sent on to be remembered.
        let api = FakeApi::with(vec![
            Ok(status(None, None)),
            Ok(started(&["https://eva.example.com"])),
        ]);
        let mut a = args(&["https://Eva.Example.com/"]);
        a.no_wait = true;
        let r = run(&api, &FakePause::new(), a, plain());
        assert_eq!(r.code, ExitCode::SUCCESS);
        assert!(r.out.starts_with(&format!(
            "Open this link in the browser on your other computer:\n\n  Internet      https://eva.example.com/app/#pair={CODE}\n"
        )), "{}", r.out);
        assert!(!r.out.contains("not encrypted") && !r.out.contains("Waiting"));
        let calls = api.calls.borrow();
        assert_eq!(
            calls[1].2,
            Some(json!({ "for": "browser", "urls": ["https://eva.example.com"] }))
        );
        assert_eq!(calls.len(), 2, "--no-wait does not poll");
    }

    #[test]
    fn a_phone_that_connects_does_not_end_the_wait_for_the_browser() {
        // A phone was the last thing connected before, and another phone connects meanwhile
        // (its claim is new, but it is not a browser). Only the browser ends the wait.
        let api = FakeApi::with(vec![
            Ok(status(None, Some(("Old iPhone", Some("phone"))))),
            Ok(started(&TWO)),
            Ok(status(
                Some("browser"),
                Some(("Demo iPhone", Some("phone"))),
            )),
            Ok(status(
                Some("browser"),
                Some(("Demo iPhone", Some("phone"))),
            )),
            Ok(status(None, Some(("Chrome on Windows", Some("browser"))))),
        ]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::SUCCESS, "{}", r.out);
        assert!(r.out.ends_with("✓ Chrome on Windows is connected.\n"));
        assert!(!r.out.contains("iPhone"), "{}", r.out);
        assert_eq!(api.calls.borrow().len(), 5);

        // `eva phone` in another terminal replaced the code and a phone used the new one: the
        // browser's code is gone, and the phone is not announced as the browser.
        let api = FakeApi::with(vec![
            Ok(status(None, None)),
            Ok(started(&TWO)),
            Ok(status(Some("phone"), None)),
        ]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(1));
        assert!(r.out.ends_with(&format!("{STOPPED}\n")), "{}", r.out);
        assert!(!r.out.contains('✓'));

        let api = FakeApi::with(vec![
            Ok(status(None, None)),
            Ok(started(&TWO)),
            Ok(status(None, Some(("Demo iPhone", Some("phone"))))),
        ]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(1));
        assert!(r.out.ends_with(&format!("{STOPPED}\n")), "{}", r.out);
        assert!(!r.out.contains('✓') && !r.out.contains("iPhone"));
    }

    #[test]
    fn an_older_eva_still_pairs_and_is_recorded_as_a_phone() {
        // An older Eva ignores `for`: its answer has no `for` and no browser links, and its
        // status does not say what connected. The links are made here and any new claim counts.
        let mut old = started(&TWO);
        let o = old.as_object_mut().unwrap();
        o.remove("for");
        o.remove("browser_links");
        let api = FakeApi::with(vec![
            Ok(status(None, Some(("Old iPhone", None)))),
            Ok(old),
            Ok(status(Some("old"), Some(("Old iPhone", None)))),
            Ok(status(None, Some(("Firefox on Linux", None)))),
        ]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::SUCCESS, "{}{}", r.out, r.err);
        assert!(r.out.contains(&format!(
            "  VPN           http://100.64.0.10:4310/app/#pair={CODE}\n"
        )));
        assert!(r.out.ends_with("✓ Firefox on Linux is connected.\n"));
    }

    #[test]
    fn loopback_only_says_how_to_fix_it_and_exits_2() {
        let none = || {
            json!({
                "code": null, "link": null, "urls": [], "addresses": [], "name": "studio",
                "expires_at": null, "ttl_seconds": null, "qr_svg": null,
                "for": "browser", "browser_links": [],
                "listening": { "bind": "127.0.0.1:4310", "loopback_only": true },
                "notes": [eva_pair::loopback_note("127.0.0.1:4310")],
            })
        };
        let api = FakeApi::with(vec![Ok(status(None, None)), Ok(none())]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(2));
        assert_eq!(
            r.err,
            "Eva only listens on this computer (127.0.0.1:4310), so another computer cannot reach it yet. To open Eva on this computer, run `eva open`. For another computer, run `eva serve lan --apply` and restart Eva (`eva service restart`), then run `eva connect` again.\n"
        );
        // The daemon's own notes talk about a phone; none of that is printed.
        assert!(r.out.is_empty(), "{}", r.out);
        assert!(!r.err.contains("phone"));
        assert_eq!(api.calls.borrow().len(), 2, "nothing to wait for");

        // The same with --json: one document that says why.
        let api = FakeApi::with(vec![Ok(status(None, None)), Ok(none())]);
        let look = Look {
            color: false,
            json: true,
        };
        let r = run(&api, &FakePause::new(), args(&[]), look);
        assert_eq!(r.code, ExitCode::from(2));
        let v: Value = serde_json::from_str(&r.out).unwrap();
        let err_text = v["error"].as_str().unwrap();
        assert!(err_text.contains("eva open"), "{err_text}");
        assert!(err_text.contains("eva serve lan --apply"), "{err_text}");
        assert!(r.err.is_empty());
    }

    #[test]
    fn no_address_found_says_so_plainly_and_still_gives_the_code_to_paste() {
        // Eva listens beyond this computer, but no address was found (a container with its own
        // network, say): the code can still be pasted at an address the person already uses.
        let api = FakeApi::with(vec![
            Ok(status(None, None)),
            Ok(started(&[])),
            Ok(status(None, Some(("Safari on macOS", Some("browser"))))),
        ]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::SUCCESS, "{}{}", r.out, r.err);
        assert_eq!(
            r.out,
            format!(
                "\
Eva found no address for this computer that another computer can use.
Open Eva in the browser on your other computer, at the address you normally use, and paste this code into the sign-in box:
  {CODE}

The code works once and for 10 minutes. Anyone who has it in that time can sign in.
Waiting for the browser to connect (press Ctrl-C to stop)...
✓ Safari on macOS is connected.
"
            )
        );

        // An older Eva makes no code without an address, and is not loopback-only here.
        let api = FakeApi::with(vec![
            Ok(status(None, None)),
            Ok(json!({
                "code": null, "link": null, "urls": [],
                "listening": { "bind": "0.0.0.0:4310", "loopback_only": false },
                "notes": eva_pair::no_address_notes(),
            })),
        ]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(2));
        assert_eq!(r.err, format!("{NO_ADDRESS}\n"));
        assert!(r.out.is_empty() && !r.err.contains("phone"));
    }

    #[test]
    fn json_prints_one_document_without_waiting_or_the_token() {
        let api = FakeApi::with(vec![Ok(status(None, None)), Ok(started(&TWO))]);
        let look = Look {
            color: false,
            json: true,
        };
        let r = run(&api, &FakePause::new(), args(&[]), look);
        assert_eq!(r.code, ExitCode::SUCCESS);
        let v: Value = serde_json::from_str(&r.out).expect("one JSON document");
        assert_eq!(
            v,
            json!({
                "code": CODE,
                "links": [
                    { "url": format!("http://192.168.1.20:4310/app/#pair={CODE}"), "kind": "same_network" },
                    { "url": format!("http://100.64.0.10:4310/app/#pair={CODE}"), "kind": "vpn" },
                ],
                "expires_at": "2026-12-05T12:10:00Z",
                "ttl_seconds": 600,
                "listening": { "bind": "0.0.0.0:4310", "loopback_only": false },
            })
        );
        assert!(!r.out.contains(TOKEN) && r.err.is_empty());
        assert_eq!(api.calls.borrow().len(), 2, "--json does not wait");
    }

    #[test]
    fn started_by_eva_is_refused() {
        for json in [false, true] {
            let api = FakeApi::default();
            let mut out = Vec::new();
            let mut err = Vec::new();
            let look = Look { color: false, json };
            let code = run_connect_with(
                &api,
                &FakePause::new(),
                args(&[]),
                look,
                true,
                &mut out,
                &mut err,
            )
            .unwrap();
            assert_eq!(code, ExitCode::from(2));
            let said = String::from_utf8(if json { out } else { err }).unwrap();
            assert!(said.contains("needs a person at this computer"), "{said}");
            assert!(said.contains("eva connect") && !said.contains("phone"));
            assert!(api.calls.borrow().is_empty(), "the daemon is never asked");
        }
    }

    #[test]
    fn errors_are_plain_and_ctrl_c_and_running_out_end_the_wait() {
        let api = FakeApi::default();
        let r = run(
            &api,
            &FakePause::new(),
            args(&["http://eva.example.com"]),
            plain(),
        );
        assert_eq!(r.code, ExitCode::from(2));
        assert!(r.err.contains("https://"), "{}", r.err);
        assert!(api.calls.borrow().is_empty());

        let api = FakeApi::with(vec![Err(DaemonError::NotFound { message: None })]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(1));
        assert_eq!(r.err.trim(), TOO_OLD);

        let api = FakeApi::with(vec![Err(DaemonError::NotRunning(
            "Eva's daemon is not answering at http://127.0.0.1:4310. Start it with: eva service start".into(),
        ))]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(1));
        assert!(r.err.contains("eva service start"));

        // Ctrl-C cancels the code.
        let api = FakeApi::with(vec![
            Ok(status(None, None)),
            Ok(started(&TWO)),
            Ok(status(Some("browser"), None)),
        ]);
        let pause = FakePause {
            interrupt_at: Some(2),
            ..FakePause::new()
        };
        let r = run(&api, &pause, args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(130));
        assert!(r
            .out
            .ends_with("Stopped waiting. The link and the code no longer work.\n"));
        let calls = api.calls.borrow();
        assert_eq!(
            (calls[3].0.as_str(), calls[3].1.as_str()),
            ("DELETE", PAIR_PATH)
        );
        drop(calls);

        // Ten minutes pass and nothing connects.
        let mut answers = vec![Ok(status(None, None)), Ok(started(&TWO))];
        for _ in 0..299 {
            answers.push(Ok(status(Some("browser"), None)));
        }
        answers.push(Ok(status(None, None)));
        let api = FakeApi::with(answers);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(1));
        assert!(
            r.out
                .ends_with("The link and the code ran out. Run `eva connect` again.\n"),
            "{}",
            r.out
        );
    }
}

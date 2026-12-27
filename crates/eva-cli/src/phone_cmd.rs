//! `eva phone`: connect the iPhone app in one step.
//!
//! ```text
//! eva phone                      show the code to scan and wait until a phone connects
//! eva phone --url <https://…>    also offer this address (repeatable; remembered for next time)
//! eva phone --name <name>        name shown on the phone
//! eva phone --no-wait            print the code and exit
//! eva phone --no-qr              print the link only
//! eva phone status               whether a code is waiting, the last phone, saved addresses
//! eva phone forget <url>         forget a saved address
//! ```
//!
//! The command asks the running daemon for a one-time code (over the owner-only local socket
//! when it is there, else over HTTP with this install's token) and shows the pairing link as a
//! QR code. The link carries the one-time code, never the sign-in token; nothing here writes it
//! to a log.

use std::cell::OnceCell;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};
use eva_setup::{RealHost, SetupHost};
use serde_json::{json, Value};

use crate::daemon_client::{DaemonClient, DaemonError};
use crate::project_cmd::{decode, socket_of, socket_request, SocketError};
use crate::setup_cmd::daemon_data_dir;

#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
pub(crate) struct PhoneArgs {
    #[command(subcommand)]
    pub(crate) action: Option<PhoneAction>,

    /// Also offer this address to the phone, like https://eva.example.com (repeatable; remembered for next time).
    #[arg(long = "url", value_name = "URL")]
    pub(crate) urls: Vec<String>,

    /// Name shown on the phone (this computer's name when left out).
    #[arg(long)]
    pub(crate) name: Option<String>,

    /// Print the code and exit instead of waiting for the phone.
    #[arg(long)]
    pub(crate) no_wait: bool,

    /// Print the link only, for terminals that cannot draw the code.
    #[arg(long)]
    pub(crate) no_qr: bool,
}

#[derive(Subcommand)]
pub(crate) enum PhoneAction {
    /// Whether a code is waiting, the last phone that connected, and the saved addresses.
    Status,

    /// Forget a saved address.
    Forget {
        /// The address to forget, like https://eva.example.com.
        url: String,
    },
}

pub(crate) const PAIR_PATH: &str = "/api/local/phone/pair";
pub(crate) const ADDRESSES_PATH: &str = "/api/local/phone/addresses";
const POLL_EVERY: Duration = Duration::from_secs(2);
/// Failed status checks in a row before waiting gives up.
const MAX_POLL_ERRORS: u32 = 3;
const TOO_OLD: &str =
    "This Eva is too old for `eva phone`. Update Eva (`eva update`) and start it again.";
const STARTED_BY_EVA: &str = "Connecting a phone hands it the sign-in token, so it needs a person at this computer. Open a terminal yourself and run: eva phone";

/// What waiting for a claim says, and which claim ends it. `eva phone` waits for a phone and
/// `eva connect` for a browser; the loop is the same.
pub(crate) struct WaitWords {
    /// The kind of claim that ends the wait: `"phone"` or `"browser"`. `None` takes any claim,
    /// for an older Eva that does not say what connected.
    pub(crate) kind: Option<&'static str>,
    /// Said when the device gave no name, as in "The phone is connected."
    pub(crate) device: &'static str,
    /// Said after Ctrl-C.
    pub(crate) interrupted: &'static str,
    /// Said when the code ran out.
    pub(crate) expired: &'static str,
    /// Said when the code stopped working before it ran out.
    pub(crate) stopped: &'static str,
    /// Said when the daemon does not know the pairing routes.
    pub(crate) too_old: &'static str,
}

const PHONE_WAIT: WaitWords = WaitWords {
    kind: Some("phone"),
    device: "The phone",
    interrupted: "Stopped waiting. The code no longer works.",
    expired: "The code expired. Run `eva phone` again.",
    stopped: "The code stopped working: it was cancelled, or wrong codes were tried too often. Run `eva phone` again.",
    too_old: TOO_OLD,
};

/// The requests `eva phone` makes, so tests can answer them without a daemon.
pub(crate) trait PhoneApi {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, DaemonError>;
}

/// Waiting between status checks; tells when the person pressed Ctrl-C.
pub(crate) trait Pause {
    /// Wait `d`; `false` when interrupted.
    fn pause(&self, d: Duration) -> bool;
    /// Time since the code was shown.
    fn elapsed(&self) -> Duration;
}

/// Local socket when it answers, else HTTP with this install's token.
pub(crate) struct RealApi {
    data_dir: PathBuf,
    socket: Option<PathBuf>,
    client: OnceCell<Result<DaemonClient, DaemonError>>,
}

impl RealApi {
    pub(crate) fn new() -> Self {
        Self::of(daemon_data_dir(&RealHost::new().home_dir()))
    }

    /// The Eva with this data folder, such as a trial.
    pub(crate) fn of(data_dir: PathBuf) -> Self {
        Self {
            socket: socket_of(&data_dir),
            data_dir,
            client: OnceCell::new(),
        }
    }
}

impl PhoneApi for RealApi {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, DaemonError> {
        if let Some(sock) = &self.socket {
            match socket_request(sock, method, path, body) {
                Ok((status, text)) => return decode(status, &text),
                Err(SocketError::NotReachable) => {}
            }
        }
        let client = match self.client.get_or_init(|| DaemonClient::connect_to(&self.data_dir)) {
            Ok(c) => c,
            Err(e) => return Err(e.clone()),
        };
        match (method, body) {
            ("GET", _) => client.get_json(path),
            ("POST", b) => client.post_json(path, b.unwrap_or(&Value::Null)),
            ("DELETE", None) => client.delete_json(path),
            ("DELETE", Some(b)) => client.delete_json_body(path, b),
            (other, _) => Err(DaemonError::Config(format!("Unsupported request {other}."))),
        }
    }
}

pub(crate) struct RealPause {
    started: Instant,
    stop: Arc<AtomicBool>,
}

impl RealPause {
    /// Starts the clock now. With `listen_for_ctrl_c`, Ctrl-C ends the next pause instead of
    /// the program, so the waiting code can be cancelled first.
    pub(crate) fn new(listen_for_ctrl_c: bool) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        if listen_for_ctrl_c {
            let flag = Arc::clone(&stop);
            let _ = ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst));
        }
        Self {
            started: Instant::now(),
            stop,
        }
    }
}

impl Pause for RealPause {
    fn pause(&self, d: Duration) -> bool {
        let until = Instant::now() + d;
        while Instant::now() < until {
            if self.stop.load(Ordering::SeqCst) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        !self.stop.load(Ordering::SeqCst)
    }

    fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
}

/// How `eva phone` prints.
#[derive(Clone, Copy)]
pub(crate) struct Look {
    /// Paint the QR code black on white with escape codes (a terminal without `NO_COLOR`).
    pub(crate) color: bool,
    pub(crate) json: bool,
}

pub(crate) fn run_phone(args: PhoneArgs, json: bool) -> io::Result<ExitCode> {
    let api = RealApi::new();
    let color = !json && eva_tui::colour_on(io::stdout().is_terminal());
    let look = Look { color, json };
    let pause = RealPause::new(args.action.is_none() && !args.no_wait && !json);
    let started_by_eva = crate::asking_off::started_by_eva();
    let mut out = io::stdout().lock();
    let mut err = io::stderr();
    run_phone_with(&api, &pause, args, look, started_by_eva, &mut out, &mut err)
}

pub(crate) fn run_phone_with(
    api: &dyn PhoneApi,
    pause: &dyn Pause,
    args: PhoneArgs,
    look: Look,
    started_by_eva: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode> {
    match args.action {
        Some(PhoneAction::Status) => cmd_status(api, look, out, err),
        Some(PhoneAction::Forget { url }) => cmd_forget(api, &url, look, out, err),
        None => {
            if started_by_eva {
                return fail(err, look, STARTED_BY_EVA, 2, out);
            }
            cmd_start(api, pause, &args, look, out, err)
        }
    }
}

/// A daemon error in plain words; `too_old` is said when the daemon does not know the route.
pub(crate) fn plain_error(e: &DaemonError, too_old: &str) -> String {
    match e {
        DaemonError::NotFound { .. } => too_old.to_string(),
        other => other.user_message(),
    }
}

pub(crate) fn fail(
    err: &mut dyn Write,
    look: Look,
    msg: &str,
    code: u8,
    out: &mut dyn Write,
) -> io::Result<ExitCode> {
    if look.json {
        writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&json!({ "error": msg })).unwrap_or_default()
        )?;
    } else {
        writeln!(err, "{msg}")?;
    }
    Ok(ExitCode::from(code))
}

pub(crate) fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn address_line(url: &str) -> String {
    labelled_line(url, url)
}

/// One line of an address list: what kind of address `url` is, then `shown` (the address
/// itself, or a link that starts with it).
pub(crate) fn labelled_line(url: &str, shown: &str) -> String {
    let label = eva_pair::classify_url(url).label();
    format!("  {label:<12}  {shown}")
}

/// What connected last, as the daemon's status says it: `"browser"`, or `"phone"` (also for an
/// older Eva, which only ever connected phones and does not say).
fn claim_kind(claim: &Value) -> &str {
    match str_of(claim, "kind") {
        "" => "phone",
        kind => kind,
    }
}

fn local_time(rfc3339: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| rfc3339.to_string())
}

fn cmd_start(
    api: &dyn PhoneApi,
    pause: &dyn Pause,
    args: &PhoneArgs,
    look: Look,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode> {
    let mut urls = Vec::new();
    for raw in &args.urls {
        match eva_pair::validate_url(raw) {
            Ok(u) => urls.push(u),
            Err(msg) => return fail(err, look, &msg, 2, out),
        }
    }
    // What the daemon remembered before, so a new phone can be told apart.
    let before = match api.call("GET", PAIR_PATH, None) {
        Ok(v) => v.get("last_claim").cloned().unwrap_or(Value::Null),
        Err(e) => return fail(err, look, &plain_error(&e, TOO_OLD), 1, out),
    };
    let mut body = json!({});
    if !urls.is_empty() {
        body["urls"] = json!(urls);
    }
    if let Some(name) = args
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        body["name"] = json!(name);
    }
    let started = match api.call("POST", PAIR_PATH, Some(&body)) {
        Ok(v) => v,
        Err(e) => return fail(err, look, &plain_error(&e, TOO_OLD), 1, out),
    };
    let link = started.get("link").and_then(Value::as_str);
    let notes: Vec<&str> = started
        .get("notes")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    if look.json {
        let shown = json!({
            "code": started.get("code"),
            "link": started.get("link"),
            "urls": started.get("urls"),
            "addresses": started.get("addresses"),
            "name": started.get("name"),
            "expires_at": started.get("expires_at"),
            "ttl_seconds": started.get("ttl_seconds"),
            "listening": started.get("listening"),
            "notes": started.get("notes"),
        });
        writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&shown).unwrap_or_default()
        )?;
        return Ok(if link.is_some() {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(2)
        });
    }

    let Some(link) = link else {
        for n in &notes {
            writeln!(out, "{n}")?;
        }
        return Ok(ExitCode::from(2));
    };
    let urls: Vec<&str> = started
        .get("urls")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let ttl = started
        .get("ttl_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(600);

    if args.no_qr {
        writeln!(
            out,
            "Open the link below on your iPhone to connect the Eva app."
        )?;
    } else {
        writeln!(out, "Scan this code with the Eva app on your iPhone.")?;
    }
    writeln!(out)?;
    writeln!(out, "The phone will try these addresses, in this order:")?;
    for u in &urls {
        writeln!(out, "{}", address_line(u))?;
    }
    writeln!(out)?;
    if !args.no_qr {
        match eva_pair::qr_terminal(link, look.color) {
            Some(qr) => {
                write!(out, "{qr}")?;
                writeln!(out)?;
            }
            None => writeln!(out, "(The link is too long to draw as a code.)\n")?,
        }
    }
    writeln!(out, "Or open this link on the phone:")?;
    writeln!(out, "{link}")?;
    writeln!(out)?;
    let minutes = ttl.div_ceil(60).max(1);
    writeln!(
        out,
        "This code works once and for {minutes} minute{}.",
        if minutes == 1 { "" } else { "s" }
    )?;
    for n in &notes {
        writeln!(out, "{n}")?;
    }
    if args.no_wait {
        return Ok(ExitCode::SUCCESS);
    }
    writeln!(
        out,
        "Waiting for the phone to connect (press Ctrl-C to stop)..."
    )?;
    out.flush()?;
    wait_for_claim(
        api,
        pause,
        &before,
        Duration::from_secs(ttl),
        &PHONE_WAIT,
        out,
        err,
    )
}

/// Check the daemon every two seconds until a new claim of the wanted kind shows up, the code
/// stops working, or the person presses Ctrl-C (which cancels the code).
pub(crate) fn wait_for_claim(
    api: &dyn PhoneApi,
    pause: &dyn Pause,
    before: &Value,
    ttl: Duration,
    words: &WaitWords,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode> {
    let mut errors = 0;
    loop {
        if !pause.pause(POLL_EVERY) {
            let _ = api.call("DELETE", PAIR_PATH, None);
            writeln!(out, "{}", words.interrupted)?;
            return Ok(ExitCode::from(130));
        }
        let status = match api.call("GET", PAIR_PATH, None) {
            Ok(v) => {
                errors = 0;
                v
            }
            Err(e) => {
                errors += 1;
                if errors >= MAX_POLL_ERRORS {
                    writeln!(err, "{}", plain_error(&e, words.too_old))?;
                    return Ok(ExitCode::from(1));
                }
                continue;
            }
        };
        let claim = status.get("last_claim").cloned().unwrap_or(Value::Null);
        // A claim of another kind is someone else's: a phone that connects while a browser is
        // awaited is not reported as the browser, and the other way round.
        let wanted = match words.kind {
            Some(kind) => claim_kind(&claim) == kind,
            None => true,
        };
        if !claim.is_null() && &claim != before && wanted {
            let device = str_of(&claim, "device_name");
            let device = if device.is_empty() {
                words.device
            } else {
                device
            };
            writeln!(out, "✓ {device} is connected.")?;
            return Ok(ExitCode::SUCCESS);
        }
        // Only one code waits at a time. When the waiting one is of another kind, it has
        // replaced ours.
        let ours = match (
            words.kind,
            status.get("waiting_for").and_then(Value::as_str),
        ) {
            (Some(kind), Some(waiting_for)) => kind == waiting_for,
            _ => true,
        };
        let waiting = ours
            && status
                .get("waiting")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        if !waiting {
            if ours && pause.elapsed() + POLL_EVERY >= ttl {
                writeln!(out, "{}", words.expired)?;
            } else {
                writeln!(out, "{}", words.stopped)?;
            }
            return Ok(ExitCode::from(1));
        }
    }
}

fn cmd_status(
    api: &dyn PhoneApi,
    look: Look,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode> {
    let status = match api.call("GET", PAIR_PATH, None) {
        Ok(v) => v,
        Err(e) => return fail(err, look, &plain_error(&e, TOO_OLD), 1, out),
    };
    if look.json {
        writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&status).unwrap_or_default()
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    if status.get("waiting").and_then(Value::as_bool) == Some(true) {
        // `eva connect` makes the same kind of code for a browser on another computer.
        let waiting_for = match str_of(&status, "waiting_for") {
            "browser" => "a browser",
            _ => "a phone",
        };
        writeln!(
            out,
            "A code is waiting for {waiting_for} until {}.",
            local_time(str_of(&status, "expires_at"))
        )?;
    } else {
        writeln!(out, "No code is waiting. Run `eva phone` to show one.")?;
    }
    match status.get("last_claim").filter(|c| !c.is_null()) {
        Some(c) => writeln!(
            out,
            "Last {} connected: {} ({}).",
            if claim_kind(c) == "browser" {
                "browser"
            } else {
                "phone"
            },
            str_of(c, "device_name"),
            local_time(str_of(c, "at"))
        )?,
        None => writeln!(out, "No phone has connected since Eva last started.")?,
    }
    let saved: Vec<&str> = status
        .get("saved_urls")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if saved.is_empty() {
        writeln!(
            out,
            "No saved addresses. Add one with `eva phone --url https://eva.example.com`."
        )?;
    } else {
        writeln!(out, "Saved addresses:")?;
        for u in saved {
            writeln!(out, "{}", address_line(u))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_forget(
    api: &dyn PhoneApi,
    url: &str,
    look: Look,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode> {
    let res = match api.call("DELETE", ADDRESSES_PATH, Some(&json!({ "url": url }))) {
        Ok(v) => v,
        Err(e) => return fail(err, look, &plain_error(&e, TOO_OLD), 1, out),
    };
    if look.json {
        writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&res).unwrap_or_default()
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    let shown = eva_pair::validate_url(url).unwrap_or_else(|_| url.trim().to_string());
    if res.get("removed").and_then(Value::as_bool) == Some(true) {
        writeln!(
            out,
            "Forgot {shown}. The phone will not be offered it again."
        )?;
        Ok(ExitCode::SUCCESS)
    } else {
        writeln!(
            err,
            "{shown} was not a saved address. See them with `eva phone status`."
        )?;
        Ok(ExitCode::from(1))
    }
}

/// Stand-ins for the daemon and the clock, shared by the tests of `eva phone` and `eva connect`.
#[cfg(test)]
pub(crate) mod fakes {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// Answers each request with the next canned answer and remembers what was asked.
    #[derive(Default)]
    pub(crate) struct FakeApi {
        pub(crate) calls: RefCell<Vec<(String, String, Option<Value>)>>,
        answers: RefCell<Vec<Result<Value, DaemonError>>>,
    }

    impl FakeApi {
        pub(crate) fn with(answers: Vec<Result<Value, DaemonError>>) -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                answers: RefCell::new(answers),
            }
        }
    }

    impl PhoneApi for FakeApi {
        fn call(
            &self,
            method: &str,
            path: &str,
            body: Option<&Value>,
        ) -> Result<Value, DaemonError> {
            self.calls
                .borrow_mut()
                .push((method.to_string(), path.to_string(), body.cloned()));
            let mut a = self.answers.borrow_mut();
            if a.is_empty() {
                Ok(Value::Null)
            } else {
                a.remove(0)
            }
        }
    }

    /// Never sleeps; each pause moves the clock on, and the n-th pause can "press Ctrl-C".
    pub(crate) struct FakePause {
        pub(crate) clock: Cell<Duration>,
        pub(crate) interrupt_at: Option<u32>,
        pub(crate) pauses: Cell<u32>,
    }

    impl FakePause {
        pub(crate) fn new() -> Self {
            Self {
                clock: Cell::new(Duration::ZERO),
                interrupt_at: None,
                pauses: Cell::new(0),
            }
        }
    }

    impl Pause for FakePause {
        fn pause(&self, d: Duration) -> bool {
            self.pauses.set(self.pauses.get() + 1);
            self.clock.set(self.clock.get() + d);
            self.interrupt_at != Some(self.pauses.get())
        }
        fn elapsed(&self) -> Duration {
            self.clock.get()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fakes::{FakeApi, FakePause};
    use super::*;

    const TOKEN: &str = "demo-sign-in-token-0123456789";
    const CODE: &str = "0123456789abcdef0123456789abcdef";

    fn args(urls: &[&str]) -> PhoneArgs {
        PhoneArgs {
            action: None,
            urls: urls.iter().map(|s| s.to_string()).collect(),
            name: None,
            no_wait: false,
            no_qr: false,
        }
    }

    fn plain() -> Look {
        Look {
            color: false,
            json: false,
        }
    }

    fn status(waiting: bool, claim: Option<&str>) -> Value {
        json!({
            "waiting": waiting,
            "expires_at": if waiting { json!("2026-12-05T12:10:00Z") } else { Value::Null },
            "last_claim": claim.map(|d| json!({ "device_name": d, "at": "2026-12-05T12:01:00Z" })),
            "saved_urls": ["https://eva.example.com"],
        })
    }

    fn started(urls: &[&str]) -> Value {
        let urls: Vec<String> = urls.iter().map(|s| s.to_string()).collect();
        json!({
            "code": CODE,
            "link": eva_pair::build_link("studio", &urls, CODE),
            "urls": urls,
            "name": "studio",
            "expires_at": "2026-12-05T12:10:00Z",
            "ttl_seconds": 600,
            "qr_svg": "<svg/>",
            "listening": { "bind": "0.0.0.0:4310", "loopback_only": false },
            "notes": ["Plain http:// on the home network is not encrypted. Use it only on a network you trust."],
            // A daemon must never send this here; if one did, it is still not printed.
            "token": TOKEN,
        })
    }

    struct Run {
        code: ExitCode,
        out: String,
        err: String,
    }

    fn run(api: &FakeApi, pause: &FakePause, a: PhoneArgs, look: Look) -> Run {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_phone_with(api, pause, a, look, false, &mut out, &mut err).unwrap();
        Run {
            code,
            out: String::from_utf8(out).unwrap(),
            err: String::from_utf8(err).unwrap(),
        }
    }

    const THREE: [&str; 3] = [
        "http://192.168.1.20:4310",
        "http://100.101.102.103:4310",
        "https://eva.example.com",
    ];

    #[test]
    fn shows_addresses_code_link_and_waits_until_the_phone_connects() {
        let api = FakeApi::with(vec![
            Ok(status(false, None)),
            Ok(started(&THREE)),
            Ok(status(true, None)),
            Ok(status(false, Some("Demo iPhone"))),
        ]);
        let r = run(
            &api,
            &FakePause::new(),
            args(&["https://eva.example.com/"]),
            plain(),
        );
        assert_eq!(r.code, ExitCode::SUCCESS, "{}{}", r.out, r.err);
        let o = &r.out;
        let lines: Vec<&str> = o.lines().collect();
        assert_eq!(lines[0], "Scan this code with the Eva app on your iPhone.");
        let i = lines
            .iter()
            .position(|l| l.starts_with("The phone will try"))
            .unwrap();
        assert_eq!(lines[i + 1], "  Same network  http://192.168.1.20:4310");
        assert_eq!(lines[i + 2], "  VPN           http://100.101.102.103:4310");
        assert_eq!(lines[i + 3], "  Internet      https://eva.example.com");
        let qr_at = o.find('█').expect("the code is drawn");
        let link_label = o.find("Or open this link on the phone:\neva://pair?v=1&name=studio&u=http%3A%2F%2F192.168.1.20%3A4310").unwrap();
        let works = o.find("This code works once and for 10 minutes.").unwrap();
        let note = o.find("not encrypted").unwrap();
        let connected = o.find("✓ Demo iPhone is connected.").unwrap();
        assert!(
            o.find("Same network").unwrap() < qr_at
                && qr_at < link_label
                && link_label < works
                && works < note
                && note < connected
        );
        assert!(!o.contains('\x1b'), "no escape codes when not painting");
        assert!(!o.contains(TOKEN) && !r.err.contains(TOKEN));

        let calls = api.calls.borrow();
        assert_eq!(calls[1].0, "POST");
        assert_eq!(
            calls[1].2,
            Some(json!({ "urls": ["https://eva.example.com"] }))
        );
        assert_eq!(calls.len(), 4);
    }

    #[test]
    fn painted_code_sets_black_on_white_and_no_qr_prints_the_link_only() {
        let api = FakeApi::with(vec![Ok(status(false, None)), Ok(started(&THREE[..1]))]);
        let mut a = args(&[]);
        a.no_wait = true;
        let r = run(
            &api,
            &FakePause::new(),
            a,
            Look {
                color: true,
                json: false,
            },
        );
        assert_eq!(r.code, ExitCode::SUCCESS);
        assert!(r.out.contains("\x1b[30;47m"));
        assert_eq!(api.calls.borrow().len(), 2, "--no-wait does not poll");

        let api = FakeApi::with(vec![Ok(status(false, None)), Ok(started(&THREE[..1]))]);
        let mut a = args(&[]);
        a.no_wait = true;
        a.no_qr = true;
        a.name = Some("studio".into());
        let r = run(
            &api,
            &FakePause::new(),
            a,
            Look {
                color: true,
                json: false,
            },
        );
        assert_eq!(r.code, ExitCode::SUCCESS);
        assert!(!r.out.contains('█') && !r.out.contains('\x1b'), "{}", r.out);
        assert!(r.out.starts_with("Open the link below on your iPhone"));
        assert!(r
            .out
            .contains("\neva://pair?v=1&name=studio&u=http%3A%2F%2F192.168.1.20%3A4310&code="));
        assert_eq!(api.calls.borrow()[1].2, Some(json!({ "name": "studio" })));
    }

    #[test]
    fn no_usable_address_prints_the_three_ways_and_exits_2() {
        let mut notes = vec![eva_pair::loopback_note("127.0.0.1:4310")];
        notes.extend(eva_pair::no_address_notes());
        let api = FakeApi::with(vec![
            Ok(status(false, None)),
            Ok(json!({
                "code": null, "link": null, "urls": [], "addresses": [], "name": "studio",
                "expires_at": null, "ttl_seconds": null, "qr_svg": null,
                "listening": { "bind": "127.0.0.1:4310", "loopback_only": true },
                "notes": notes,
            })),
        ]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(2));
        assert!(!r.out.contains('█') && !r.out.contains("eva://"));
        assert!(r.out.contains("eva serve lan --apply"));
        assert!(r.out.contains("Tailscale"));
        assert!(r.out.contains("eva phone --url https://eva.example.com"));
        assert_eq!(api.calls.borrow().len(), 2);
    }

    #[test]
    fn expired_while_waiting_and_ctrl_c_cancel_the_code() {
        let mut answers = vec![Ok(status(false, None)), Ok(started(&THREE[..1]))];
        for _ in 0..299 {
            answers.push(Ok(status(true, None)));
        }
        answers.push(Ok(status(false, None)));
        let api = FakeApi::with(answers);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(1));
        assert!(
            r.out
                .ends_with("The code expired. Run `eva phone` again.\n"),
            "{}",
            r.out
        );

        // The code stops early (cancelled elsewhere or too many wrong codes).
        let api = FakeApi::with(vec![
            Ok(status(false, Some("Old iPhone"))),
            Ok(started(&THREE[..1])),
            Ok(status(false, Some("Old iPhone"))),
        ]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(1));
        assert!(r.out.contains("The code stopped working"), "{}", r.out);

        let api = FakeApi::with(vec![
            Ok(status(false, None)),
            Ok(started(&THREE[..1])),
            Ok(status(true, None)),
        ]);
        let pause = FakePause {
            interrupt_at: Some(2),
            ..FakePause::new()
        };
        let r = run(&api, &pause, args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(130));
        assert!(r
            .out
            .ends_with("Stopped waiting. The code no longer works.\n"));
        let calls = api.calls.borrow();
        assert_eq!(
            (calls[3].0.as_str(), calls[3].1.as_str()),
            ("DELETE", PAIR_PATH)
        );
    }

    #[test]
    fn errors_are_plain_and_bad_addresses_never_reach_the_daemon() {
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

        let api = FakeApi::with(vec![Err(DaemonError::NotRunning(
            "Eva's daemon is not answering at http://127.0.0.1:4310. Start it with: eva service start".into(),
        ))]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(1));
        assert!(r.err.contains("eva service start"));

        let api = FakeApi::with(vec![
            Ok(status(false, None)),
            Err(DaemonError::Conflict("No sign-in token is set, so a phone cannot sign in. Run `eva setup` on this computer to make one.".into())),
        ]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(1));
        assert!(r.err.contains("eva setup"));

        let api = FakeApi::with(vec![Err(DaemonError::NotFound { message: None })]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.err.trim(), TOO_OLD);

        // Something Eva started may not hand out the token.
        let api = FakeApi::default();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_phone_with(
            &api,
            &FakePause::new(),
            args(&[]),
            plain(),
            true,
            &mut out,
            &mut err,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(2));
        assert!(String::from_utf8(err)
            .unwrap()
            .contains("needs a person at this computer"));
        assert!(api.calls.borrow().is_empty());
    }

    #[test]
    fn status_and_forget() {
        let api = FakeApi::with(vec![Ok(status(true, Some("Demo iPhone")))]);
        let mut a = args(&[]);
        a.action = Some(PhoneAction::Status);
        let r = run(&api, &FakePause::new(), a, plain());
        assert_eq!(r.code, ExitCode::SUCCESS);
        assert!(
            r.out.starts_with("A code is waiting for a phone until "),
            "{}",
            r.out
        );
        assert!(r.out.contains("Last phone connected: Demo iPhone ("));
        assert!(r
            .out
            .contains("Saved addresses:\n  Internet      https://eva.example.com\n"));

        let api = FakeApi::with(vec![Ok(
            json!({ "waiting": false, "expires_at": null, "last_claim": null, "saved_urls": [] }),
        )]);
        let mut a = args(&[]);
        a.action = Some(PhoneAction::Status);
        let r = run(&api, &FakePause::new(), a, plain());
        assert!(
            r.out.contains("No code is waiting.")
                && r.out.contains("No phone has connected")
                && r.out.contains("No saved addresses.")
        );

        let api = FakeApi::with(vec![Ok(json!({ "removed": true, "saved_urls": [] }))]);
        let mut a = args(&[]);
        a.action = Some(PhoneAction::Forget {
            url: "https://EVA.example.com/".into(),
        });
        let r = run(&api, &FakePause::new(), a, plain());
        assert_eq!(r.code, ExitCode::SUCCESS);
        assert_eq!(
            r.out,
            "Forgot https://eva.example.com. The phone will not be offered it again.\n"
        );
        assert_eq!(
            api.calls.borrow()[0],
            (
                "DELETE".to_string(),
                ADDRESSES_PATH.to_string(),
                Some(json!({ "url": "https://EVA.example.com/" }))
            )
        );

        let api = FakeApi::with(vec![Ok(json!({ "removed": false, "saved_urls": [] }))]);
        let mut a = args(&[]);
        a.action = Some(PhoneAction::Forget {
            url: "https://other.example.com".into(),
        });
        let r = run(&api, &FakePause::new(), a, plain());
        assert_eq!(r.code, ExitCode::from(1));
        assert!(r.err.contains("was not a saved address"));
    }

    #[test]
    fn a_browser_that_connected_is_not_called_a_phone() {
        let browser_claim = json!({
            "device_name": "Firefox on Linux",
            "kind": "browser",
            "at": "2026-12-05T12:01:00Z",
        });
        // `eva phone status` says what the code waits for and what connected last.
        let api = FakeApi::with(vec![Ok(json!({
            "waiting": true,
            "waiting_for": "browser",
            "expires_at": "2026-12-05T12:10:00Z",
            "last_claim": browser_claim,
            "saved_urls": [],
        }))]);
        let mut a = args(&[]);
        a.action = Some(PhoneAction::Status);
        let r = run(&api, &FakePause::new(), a, plain());
        assert_eq!(r.code, ExitCode::SUCCESS);
        assert!(
            r.out.starts_with("A code is waiting for a browser until "),
            "{}",
            r.out
        );
        assert!(r.out.contains("Last browser connected: Firefox on Linux ("));
        assert!(!r.out.contains("Last phone") && !r.out.contains("for a phone"));

        // While `eva phone` waits, a browser that connects is not announced as the phone.
        let api = FakeApi::with(vec![
            Ok(status(false, None)),
            Ok(started(&THREE[..1])),
            Ok(json!({
                "waiting": true,
                "waiting_for": "phone",
                "expires_at": "2026-12-05T12:10:00Z",
                "last_claim": browser_claim,
                "saved_urls": [],
            })),
            Ok(json!({
                "waiting": false,
                "waiting_for": null,
                "expires_at": null,
                "last_claim": { "device_name": "Demo iPhone", "kind": "phone", "at": "2026-12-05T12:02:00Z" },
                "saved_urls": [],
            })),
        ]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::SUCCESS, "{}{}", r.out, r.err);
        assert!(
            r.out.ends_with("✓ Demo iPhone is connected.\n"),
            "{}",
            r.out
        );
        assert!(!r.out.contains("Firefox"));

        // `eva connect` in another terminal replaced the phone's code.
        let api = FakeApi::with(vec![
            Ok(status(false, None)),
            Ok(started(&THREE[..1])),
            Ok(json!({
                "waiting": true,
                "waiting_for": "browser",
                "expires_at": "2026-12-05T12:10:00Z",
                "last_claim": null,
                "saved_urls": [],
            })),
        ]);
        let r = run(&api, &FakePause::new(), args(&[]), plain());
        assert_eq!(r.code, ExitCode::from(1));
        assert!(r.out.contains("The code stopped working"), "{}", r.out);
    }

    #[test]
    fn json_prints_one_document_without_waiting_or_the_token() {
        let api = FakeApi::with(vec![Ok(status(false, None)), Ok(started(&THREE))]);
        let r = run(
            &api,
            &FakePause::new(),
            args(&[]),
            Look {
                color: false,
                json: true,
            },
        );
        assert_eq!(r.code, ExitCode::SUCCESS);
        let v: Value = serde_json::from_str(&r.out).unwrap();
        assert_eq!(v["code"], CODE);
        assert!(v.get("token").is_none() && v.get("qr_svg").is_none());
        assert!(!r.out.contains(TOKEN));
        assert_eq!(api.calls.borrow().len(), 2);
    }
}

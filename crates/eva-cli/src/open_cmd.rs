//! Open Eva's web interface in the default browser (`eva open`).

use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use clap::Args;
use eva_setup::{Platform, RealHost, SetupHost, CONFIG_FILE_NAME};
use serde::{Deserialize, Serialize};

use crate::program_lookup;
use crate::service_cmd::{daemon_not_answering_message, daemon_on_path};
use crate::setup_cmd::{daemon_data_dir, resolve_daemon_bin};
use crate::{emit_error, out_line, print_json, Style};

pub(crate) const DEFAULT_BIND: &str = "127.0.0.1:4310";
const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Args)]
pub(crate) struct OpenArgs {
    /// Print the web interface address and exit without opening a browser.
    #[arg(long)]
    pub(crate) print: bool,

    /// Open the web interface in its own window without browser controls when supported.
    #[arg(long)]
    pub(crate) app: bool,

    /// Start the daemon in the background if it is not already answering.
    #[arg(long)]
    pub(crate) start: bool,

    /// Use a specific Eva data folder instead of the default EVA_HOME.
    #[arg(long, value_name = "DIR")]
    pub(crate) home: Option<PathBuf>,
}

#[derive(Serialize)]
struct OpenOutput {
    url: String,
    reachable: bool,
    opened: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    app_mode: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    browser: Option<String>,
}

#[derive(Default, Deserialize)]
struct PartialEvaConfig {
    #[serde(default)]
    server: PartialServerConfig,
}

#[derive(Default, Deserialize)]
struct PartialServerConfig {
    bind: Option<String>,
}

/// Host abstraction for probing the daemon and launching the browser.
pub(crate) trait OpenHost {
    fn check_health(&self, host: &str, port: u16) -> Result<(), String>;
    fn start_daemon(&self, daemon_bin: &Path, data_dir: &Path) -> Result<(), String>;
    fn open_browser(&self, url: &str) -> Result<(), String>;
    /// Try to open `url` in an app-mode window (no browser controls).
    /// Returns `Ok(Some(browser_name))` when launched, `Ok(None)` when no supported browser is installed.
    fn open_app_window(&self, url: &str) -> Result<Option<String>, String>;
}

pub(crate) struct SystemOpenHost {
    platform: Platform,
}

impl SystemOpenHost {
    pub(crate) fn new(platform: Platform) -> Self {
        Self { platform }
    }
}

fn app_browser_candidates(platform: Platform) -> &'static [(&'static str, &'static str)] {
    match platform {
        Platform::Linux => &[
            ("google-chrome", "Google Chrome"),
            ("google-chrome-stable", "Google Chrome"),
            ("chromium", "Chromium"),
            ("chromium-browser", "Chromium"),
            ("brave-browser", "Brave"),
            ("microsoft-edge", "Microsoft Edge"),
            ("microsoft-edge-stable", "Microsoft Edge"),
            ("vivaldi", "Vivaldi"),
        ],
        Platform::MacOs => &[
            ("google-chrome", "Google Chrome"),
            ("chromium", "Chromium"),
            ("brave-browser", "Brave"),
            ("microsoft-edge", "Microsoft Edge"),
            ("vivaldi", "Vivaldi"),
            (
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                "Google Chrome",
            ),
            (
                "/Applications/Chromium.app/Contents/MacOS/Chromium",
                "Chromium",
            ),
            (
                "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
                "Brave",
            ),
            (
                "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
                "Microsoft Edge",
            ),
            (
                "/Applications/Vivaldi.app/Contents/MacOS/Vivaldi",
                "Vivaldi",
            ),
        ],
        Platform::Windows => &[
            ("chrome", "Google Chrome"),
            ("msedge", "Microsoft Edge"),
            ("brave", "Brave"),
            ("chromium", "Chromium"),
            ("vivaldi", "Vivaldi"),
            (
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                "Microsoft Edge",
            ),
            (
                r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
                "Microsoft Edge",
            ),
            (
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                "Google Chrome",
            ),
            (
                r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
                "Google Chrome",
            ),
            (
                r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
                "Brave",
            ),
        ],
    }
}

fn launch_app_browser_with<F, L>(
    platform: Platform,
    url: &str,
    mut find_bin: F,
    mut launch: L,
) -> Result<Option<String>, String>
where
    F: FnMut(&str) -> Option<PathBuf>,
    L: FnMut(&Path, &str) -> Result<(), String>,
{
    let app_arg = format!("--app={url}");
    for &(candidate, label) in app_browser_candidates(platform) {
        if let Some(exe) = find_bin(candidate) {
            launch(&exe, &app_arg)?;
            return Ok(Some(label.to_string()));
        }
    }
    Ok(None)
}

impl OpenHost for SystemOpenHost {
    fn check_health(&self, host: &str, port: u16) -> Result<(), String> {
        probe_daemon_health(host, port)
    }

    fn start_daemon(&self, daemon_bin: &Path, data_dir: &Path) -> Result<(), String> {
        let mut cmd = Command::new(daemon_bin);
        cmd.arg("--home")
            .arg(data_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW (0x08000000) | CREATE_NEW_PROCESS_GROUP (0x00000200).
            // Never combine CREATE_NO_WINDOW with DETACHED_PROCESS: Win32 treats them
            // as mutually exclusive and detached daemons pop open Windows Terminal for
            // child console processes.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
        }
        cmd.spawn().map(|_| ()).map_err(|e| {
            format!(
                "Could not start Eva daemon '{}': {e}",
                daemon_bin.display()
            )
        })
    }

    fn open_browser(&self, url: &str) -> Result<(), String> {
        let (program, args): (&str, Vec<&str>) = match self.platform {
            Platform::Linux => ("xdg-open", vec![url]),
            Platform::MacOs => ("open", vec![url]),
            Platform::Windows => ("cmd", vec!["/C", "start", "", url]),
        };
        let exe = program_lookup::find_program(program).ok_or_else(|| {
            format!("Could not find browser launcher '{program}' on PATH. Open {url} manually.")
        })?;
        let mut cmd = Command::new(&exe);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let status = cmd
            .status()
            .map_err(|e| format!("Could not launch default browser via '{program}': {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!(
                "Browser launcher '{program}' exited with status {:?}. Open {url} manually.",
                status.code()
            ))
        }
    }

    fn open_app_window(&self, url: &str) -> Result<Option<String>, String> {
        launch_app_browser_with(
            self.platform,
            url,
            program_lookup::find_program,
            |exe, app_arg| {
            let mut cmd = Command::new(exe);
            cmd.arg(app_arg)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            cmd.spawn()
                .map(|_| ())
                .map_err(|e| {
                    format!(
                        "Could not launch browser window via '{}': {e}",
                        exe.display()
                    )
                })
        })
    }
}

pub(crate) fn run_open(args: OpenArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    let setup_host = RealHost::new();
    let data_dir = args
        .home
        .unwrap_or_else(|| daemon_data_dir(&setup_host.home_dir()));
    let daemon_bin = resolve_daemon_bin(setup_host.platform());
    let on_path = daemon_on_path(setup_host.platform());
    let open_host = SystemOpenHost::new(setup_host.platform());
    run_open_with_host(
        &setup_host,
        &data_dir,
        &daemon_bin,
        on_path,
        args.print,
        args.app,
        args.start,
        &open_host,
        json,
        style,
    )
}

#[cfg(test)]
pub(crate) fn run_open_with(
    data_dir: &Path,
    print_only: bool,
    app_mode: bool,
    host: &dyn OpenHost,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let setup_host = RealHost::new();
    let daemon_bin = resolve_daemon_bin(setup_host.platform());
    let on_path = daemon_on_path(setup_host.platform());
    run_open_with_host(
        &setup_host,
        data_dir,
        &daemon_bin,
        on_path,
        print_only,
        app_mode,
        false,
        host,
        json,
        style,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_open_with_host(
    setup_host: &dyn SetupHost,
    data_dir: &Path,
    daemon_bin: &Path,
    on_path: bool,
    print_only: bool,
    app_mode: bool,
    start_if_stopped: bool,
    host: &dyn OpenHost,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let bind = match read_configured_bind(data_dir) {
        Ok(b) => b,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let (connect_host, port, url) = match resolve_app_address(&bind) {
        Ok(parts) => parts,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    if print_only {
        if json {
            return print_json(&OpenOutput {
                url,
                reachable: false,
                opened: false,
                app_mode: None,
                browser: None,
            });
        }
        out_line(&url)?;
        return Ok(ExitCode::SUCCESS);
    }

    if host.check_health(&connect_host, port).is_err() {
        let mut ready = false;
        if start_if_stopped {
            if let Err(err) = host.start_daemon(daemon_bin, data_dir) {
                return emit_error(&err, json, 1);
            }
            if host.check_health(&connect_host, port).is_ok() {
                ready = true;
            } else {
                for _ in 0..20 {
                    std::thread::sleep(Duration::from_millis(150));
                    if host.check_health(&connect_host, port).is_ok() {
                        ready = true;
                        break;
                    }
                }
            }
        }
        if !ready {
            let msg = daemon_not_answering_message(&url, setup_host, data_dir, daemon_bin, on_path);
            return emit_error(&msg, json, 1);
        }
    }

    if app_mode {
        match host.open_app_window(&url) {
            Ok(Some(browser)) => {
                if json {
                    return print_json(&OpenOutput {
                        url,
                        reachable: true,
                        opened: true,
                        app_mode: Some(true),
                        browser: Some(browser),
                    });
                }
                out_line(&style.green(&format!(
                    "Opened {url} in its own window using {browser}."
                )))?;
                return Ok(ExitCode::SUCCESS);
            }
            Ok(None) => {
                if let Err(err) = host.open_browser(&url) {
                    return emit_error(&err, json, 1);
                }
                if json {
                    return print_json(&OpenOutput {
                        url,
                        reachable: true,
                        opened: true,
                        app_mode: Some(false),
                        browser: None,
                    });
                }
                out_line(&style.yellow(&format!(
                    "No app-mode browser was found on this computer; opened {url} in your default browser instead."
                )))?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(err) => return emit_error(&err, json, 1),
        }
    }

    if let Err(err) = host.open_browser(&url) {
        return emit_error(&err, json, 1);
    }

    if json {
        return print_json(&OpenOutput {
            url,
            reachable: true,
            opened: true,
            app_mode: Some(false),
            browser: None,
        });
    }

    out_line(&style.green(&format!("Opened {url} in your default browser.")))?;
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn read_configured_bind_if_present(data_dir: &Path) -> Result<Option<String>, String> {
    let config_path = data_dir.join(CONFIG_FILE_NAME);
    if !config_path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&config_path)
        .map_err(|e| format!("Could not read config file '{}': {e}", config_path.display()))?;
    let parsed = toml::from_str::<PartialEvaConfig>(&raw)
        .map_err(|e| crate::settings_cmd::format_toml_parse_error(&config_path, &raw, &e))?;
    Ok(Some(
        parsed
            .server
            .bind
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_BIND.to_string()),
    ))
}

pub(crate) fn read_configured_bind(data_dir: &Path) -> Result<String, String> {
    Ok(read_configured_bind_if_present(data_dir)?.unwrap_or_else(|| DEFAULT_BIND.to_string()))
}

/// Normalize a `[server] bind` value into `(connect_host, port, "http://<host>:<port>/app/")`.
pub(crate) fn resolve_app_address(bind: &str) -> Result<(String, u16, String), String> {
    let trimmed = bind.trim();
    if trimmed.is_empty() {
        return Err("Configured [server] bind address is empty.".to_string());
    }
    let (raw_host, port_str) = if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((h, after)) = rest.split_once("]:") else {
            return Err(format!("Invalid [server] bind address '{trimmed}'."));
        };
        (h, after)
    } else {
        let Some((h, p)) = trimmed.rsplit_once(':') else {
            return Err(format!("Invalid [server] bind address '{trimmed}'."));
        };
        (h, p)
    };

    let port: u16 = port_str
        .parse()
        .map_err(|_| format!("Invalid port in [server] bind address '{trimmed}'."))?;
    if port == 0 {
        return Err(format!("Invalid port 0 in [server] bind address '{trimmed}'."));
    }

    let connect_host = match raw_host {
        "" | "0.0.0.0" => "127.0.0.1".to_string(),
        "::" => "::1".to_string(),
        other => other.to_string(),
    };
    let url_host = if connect_host.contains(':') {
        format!("[{connect_host}]")
    } else {
        connect_host.clone()
    };
    let url = format!("http://{url_host}:{port}/app/");
    Ok((connect_host, port, url))
}

fn probe_daemon_health(host: &str, port: u16) -> Result<(), String> {
    let addr = resolve_socket_addr(host, port)?;
    let mut stream = TcpStream::connect_timeout(&addr, HEALTH_TIMEOUT)
        .map_err(|e| format!("connection refused or timed out: {e}"))?;
    let _ = stream.set_read_timeout(Some(HEALTH_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HEALTH_TIMEOUT));

    let host_header = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let request = format!(
        "GET /api/health HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("could not send health request: {e}"))?;
    let _ = stream.flush();

    let mut buf = [0u8; 512];
    let n = stream
        .read(&mut buf)
        .map_err(|e| format!("could not read health response: {e}"))?;
    if n == 0 {
        return Err("empty response from daemon".to_string());
    }
    let header = String::from_utf8_lossy(&buf[..n]);
    let status_line = header.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok());
    match status_code {
        Some(200..=399) => Ok(()),
        Some(code) => Err(format!("daemon returned HTTP {code}")),
        None => Err("unexpected response from daemon".to_string()),
    }
}

fn resolve_socket_addr(host: &str, port: u16) -> Result<SocketAddr, String> {
    (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("could not resolve {host}:{port}: {e}"))?
        .next()
        .ok_or_else(|| format!("could not resolve {host}:{port}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "eva-open-cmd-{tag}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct FakeOpenHost {
        health_ok: std::cell::Cell<bool>,
        start_flips_health: bool,
        started: RefCell<Option<(PathBuf, PathBuf)>>,
        opened: RefCell<Option<String>>,
        app_browser: Option<String>,
        app_opened: RefCell<Option<String>>,
    }

    impl FakeOpenHost {
        fn new(health_ok: bool) -> Self {
            Self {
                health_ok: std::cell::Cell::new(health_ok),
                start_flips_health: false,
                started: RefCell::new(None),
                opened: RefCell::new(None),
                app_browser: None,
                app_opened: RefCell::new(None),
            }
        }
    }

    impl OpenHost for FakeOpenHost {
        fn check_health(&self, _host: &str, _port: u16) -> Result<(), String> {
            if self.health_ok.get() {
                Ok(())
            } else {
                Err("connection refused".to_string())
            }
        }

        fn start_daemon(&self, daemon_bin: &Path, data_dir: &Path) -> Result<(), String> {
            *self.started.borrow_mut() = Some((daemon_bin.to_path_buf(), data_dir.to_path_buf()));
            if self.start_flips_health {
                self.health_ok.set(true);
            }
            Ok(())
        }

        fn open_browser(&self, url: &str) -> Result<(), String> {
            *self.opened.borrow_mut() = Some(url.to_string());
            Ok(())
        }

        fn open_app_window(&self, url: &str) -> Result<Option<String>, String> {
            if let Some(ref browser) = self.app_browser {
                *self.app_opened.borrow_mut() = Some(url.to_string());
                Ok(Some(browser.clone()))
            } else {
                Ok(None)
            }
        }
    }

    #[test]
    fn normalizes_wildcard_and_ipv6_bind_addresses() {
        let (h, p, url) = resolve_app_address("0.0.0.0:4310").unwrap();
        assert_eq!((h.as_str(), p, url.as_str()), ("127.0.0.1", 4310, "http://127.0.0.1:4310/app/"));

        let (h, p, url) = resolve_app_address("[::]:5000").unwrap();
        assert_eq!((h.as_str(), p, url.as_str()), ("::1", 5000, "http://[::1]:5000/app/"));
    }

    #[test]
    fn open_checks_health_before_launching_browser() {
        let dir = TempDir::new("health-check");
        fs::write(
            dir.0.join(CONFIG_FILE_NAME),
            "[server]\nbind = \"127.0.0.1:4321\"\n",
        )
        .unwrap();
        let style = Style { color: false };

        let down = FakeOpenHost::new(false);
        let code = run_open_with(&dir.0, false, false, &down, false, &style).unwrap();
        assert_eq!(code, ExitCode::from(1));
        assert!(down.opened.borrow().is_none());

        let up = FakeOpenHost::new(true);
        let code = run_open_with(&dir.0, false, false, &up, false, &style).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(
            up.opened.borrow().as_deref(),
            Some("http://127.0.0.1:4321/app/")
        );
    }

    #[test]
    fn open_app_uses_app_window_when_available_and_falls_back_otherwise() {
        let dir = TempDir::new("app-mode");
        fs::write(
            dir.0.join(CONFIG_FILE_NAME),
            "[server]\nbind = \"127.0.0.1:4322\"\n",
        )
        .unwrap();
        let style = Style { color: false };

        // App-mode browser present
        let mut with_app = FakeOpenHost::new(true);
        with_app.app_browser = Some("Chromium".to_string());
        let code = run_open_with(&dir.0, false, true, &with_app, false, &style).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(
            with_app.app_opened.borrow().as_deref(),
            Some("http://127.0.0.1:4322/app/")
        );
        assert!(with_app.opened.borrow().is_none());

        // App-mode browser absent -> falls back to default browser
        let without_app = FakeOpenHost::new(true);
        let code = run_open_with(&dir.0, false, true, &without_app, false, &style).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(without_app.app_opened.borrow().is_none());
        assert_eq!(
            without_app.opened.borrow().as_deref(),
            Some("http://127.0.0.1:4322/app/")
        );
    }

    #[test]
    fn app_browser_launcher_passes_single_app_argument() {
        let mut launched: Option<(PathBuf, String)> = None;
        let found = launch_app_browser_with(
            Platform::Linux,
            "http://127.0.0.1:4310/app/",
            |name| {
                if name == "chromium" {
                    Some(PathBuf::from("/usr/bin/chromium"))
                } else {
                    None
                }
            },
            |exe, arg| {
                launched = Some((exe.to_path_buf(), arg.to_string()));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(found.as_deref(), Some("Chromium"));
        assert_eq!(
            launched,
            Some((
                PathBuf::from("/usr/bin/chromium"),
                "--app=http://127.0.0.1:4310/app/".to_string()
            ))
        );
    }

    #[test]
    fn loopback_health_probe_accepts_200_ok() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener.set_nonblocking(true).expect("nonblocking");
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut sock, _)) => {
                        let _ = sock.set_nonblocking(false);
                        let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
                        let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
                        let mut req = [0u8; 256];
                        let _ = sock.read(&mut req);
                        let _ = sock.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}",
                        );
                        return;
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => return,
                }
            }
        });

        let res = probe_daemon_health("127.0.0.1", port);
        handle.join().unwrap();
        assert!(res.is_ok(), "expected ok health probe, got: {res:?}");
    }

    #[test]
    fn open_start_launches_daemon_before_opening_browser() {
        let dir = TempDir::new("auto-start");
        fs::write(
            dir.0.join(CONFIG_FILE_NAME),
            "[server]\nbind = \"127.0.0.1:4323\"\n",
        )
        .unwrap();
        let style = Style { color: false };
        let setup_host = RealHost::new();
        let daemon_bin = PathBuf::from("eva-d");

        let mut host = FakeOpenHost::new(false);
        host.start_flips_health = true;
        host.app_browser = Some("Microsoft Edge".to_string());

        let code = run_open_with_host(
            &setup_host,
            &dir.0,
            &daemon_bin,
            true,
            false,
            true,
            true,
            &host,
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(
            *host.started.borrow(),
            Some((daemon_bin, dir.0.clone()))
        );
        assert_eq!(
            host.app_opened.borrow().as_deref(),
            Some("http://127.0.0.1:4323/app/")
        );
    }
}

//! Native Windows system tray launcher and daemon supervisor for Eva (`eva-tray`).
//!
//! Runs with `#![cfg_attr(windows, windows_subsystem = "windows")]` so clicking a desktop
//! shortcut or keeping Eva alive in the Windows notification area never creates or flashes a
//! console or Windows Terminal window.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

#[cfg(any(windows, test))]
use eva_doctor::settings::{ask_eva_d, path_in_use, SettingsCheck};
#[cfg(any(windows, test))]
use serde::Deserialize;
#[cfg(any(windows, test))]
use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    path::Path,
    sync::Mutex,
    time::Duration,
};

#[cfg(any(windows, test))]
const DEFAULT_BIND: &str = "127.0.0.1:4310";
#[cfg(any(windows, test))]
const CONFIG_FILE_NAME: &str = "eva.toml";
#[cfg(windows)]
const PID_FILE_NAME: &str = "eva-d.pid";
#[cfg(not(windows))]
const PKG_VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(any(windows, test))]
const ICON_SIZE: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
struct TrayArgs {
    home: Option<PathBuf>,
    no_open: bool,
    /// A page of Eva from an `eva:` link, such as `#/routines`.
    page: Option<String>,
    /// The installer asks this program to end the Eva in that folder.
    stop_in: Option<PathBuf>,
    show_help: bool,
    show_version: bool,
}

#[cfg(any(windows, test))]
#[derive(Default, Deserialize)]
struct PartialEvaConfig {
    #[serde(default)]
    server: PartialServerConfig,
}

#[cfg(any(windows, test))]
#[derive(Default, Deserialize)]
struct PartialServerConfig {
    bind: Option<String>,
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedAddress {
    connect_host: String,
    port: u16,
    display_addr: String,
    base_app_url: String,
}

#[cfg(any(windows, test))]
impl ResolvedAddress {
    fn app_url(&self, fragment: Option<&str>) -> String {
        match fragment {
            Some(frag) if !frag.is_empty() => format!("{}{frag}", self.base_app_url),
            _ => self.base_app_url.clone(),
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DaemonState {
    Starting,
    Running,
    Restarting,
    Stopped,
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum HealthProbe {
    Healthy {
        data_dir: Option<String>,
    },
    Unhealthy,
}

fn parse_tray_args<I, S>(iter: I) -> Result<TrayArgs, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut args = TrayArgs {
        home: None,
        no_open: false,
        page: None,
        stop_in: None,
        show_help: false,
        show_version: false,
    };
    let mut it = iter.into_iter();
    while let Some(raw) = it.next() {
        let arg = raw.as_ref();
        if (arg == "--home" || arg.starts_with("--home=")) && args.home.is_some() {
            return Err("Specify `--home` only once.".to_string());
        }
        match arg {
            "--no-open" => args.no_open = true,
            "-h" | "--help" => args.show_help = true,
            "-V" | "--version" => args.show_version = true,
            "--page" => {
                let link = it.next().ok_or_else(|| "Missing page after `--page`.".to_string())?;
                let page = link.as_ref().strip_prefix("eva:").and_then(eva_setup::own_page);
                args.page = Some(page.ok_or_else(|| "That is not a page of Eva.".to_string())?.to_string());
                // Another program wrote the link. Nothing after it may count as an option.
                if it.next().is_some() {
                    return Err("Nothing may follow the page.".to_string());
                }
                break;
            }
            "--stop-in" => {
                let folder = it.next().filter(|value| !value.as_ref().trim().is_empty());
                let folder = folder.ok_or_else(|| "Missing folder after `--stop-in`.".to_string())?;
                args.stop_in = Some(PathBuf::from(folder.as_ref().trim().trim_end_matches(['\\', '"'])));
            }
            "--home" => {
                let value = it
                    .next()
                    .ok_or_else(|| "Missing path after `--home`.".to_string())?;
                let trimmed = value.as_ref().trim();
                if trimmed.is_empty() || trimmed.starts_with('-') {
                    return Err("Missing path after `--home`.".to_string());
                }
                args.home = Some(PathBuf::from(trimmed));
            }
            other => {
                if let Some(rest) = other.strip_prefix("--home=") {
                    let trimmed = rest.trim();
                    if trimmed.is_empty() {
                        return Err("`--home` path cannot be empty.".to_string());
                    }
                    args.home = Some(PathBuf::from(trimmed));
                } else {
                    return Err(format!("Unknown argument '{other}'."));
                }
            }
        }
    }
    Ok(args)
}

#[cfg(windows)]
fn default_data_dir() -> PathBuf {
    if let Some(dir) = env::var_os("EVA_HOME").filter(|v| !v.to_string_lossy().trim().is_empty()) {
        return PathBuf::from(dir);
    }
    let home = env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .or_else(|| env::var_os("HOME").filter(|v| !v.is_empty()));
    match home {
        Some(h) => PathBuf::from(h).join(".eva-runtime"),
        None => PathBuf::from(".eva-runtime"),
    }
}

#[cfg(windows)]
fn resolve_home_dir(arg_home: Option<PathBuf>) -> PathBuf {
    let raw = arg_home.unwrap_or_else(default_data_dir);
    std::path::absolute(&raw).unwrap_or(raw)
}

/// What `eva-d` says about a settings file. Only it knows every setting. The tray looks every few
/// seconds, so it asks again only after the text changed.
#[cfg(any(windows, test))]
fn ask_once(path: &Path) -> SettingsCheck {
    static LAST: Mutex<Option<(PathBuf, String, SettingsCheck)>> = Mutex::new(None);
    let Ok(text) = fs::read_to_string(path) else {
        return ask_eva_d(path);
    };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, answer)) = last.as_ref().filter(|(p, t, _)| p == path && *t == text) {
        return answer.clone();
    }
    let answer = ask_eva_d(path);
    *last = (answer != SettingsCheck::NotAsked).then(|| (path.to_path_buf(), text, answer.clone()));
    answer
}

#[cfg(any(windows, test))]
fn read_configured_bind(data_dir: &Path, reader: fn(&Path) -> SettingsCheck) -> String {
    // Eva starts with her last working settings when the file is broken, so look for her there.
    let env = eva_doctor::RealEnv::new().at(data_dir.to_path_buf()).with_settings_reader(reader);
    let config = path_in_use(&env)
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|raw| toml::from_str::<PartialEvaConfig>(&raw).ok());
    let Some(parsed) = config else {
        return DEFAULT_BIND.to_string();
    };
    parsed
        .server
        .bind
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_BIND.to_string())
}

#[cfg(any(windows, test))]
fn resolve_app_address(bind: &str) -> Result<ResolvedAddress, String> {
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
    let display_addr = format!("{url_host}:{port}");
    let base_app_url = format!("http://{display_addr}/app/");
    Ok(ResolvedAddress {
        connect_host,
        port,
        display_addr,
        base_app_url,
    })
}

#[cfg(any(windows, test))]
fn current_address(data_dir: &Path) -> ResolvedAddress {
    let bind = read_configured_bind(data_dir, ask_once);
    resolve_app_address(&bind)
        .or_else(|_| resolve_app_address(DEFAULT_BIND))
        .expect("default bind address is valid")
}

#[cfg(any(windows, test))]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

#[cfg(any(windows, test))]
fn normalize_home_key(home: &Path) -> String {
    let mut s = home.to_string_lossy().replace('/', "\\");
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s.to_ascii_lowercase()
}

#[cfg(any(windows, test))]
fn home_instance_hash(home: &Path) -> u64 {
    fnv1a_64(normalize_home_key(home).as_bytes())
}

#[cfg(any(windows, test))]
fn mutex_name_for_home(home: &Path) -> String {
    format!("Local\\EvaTray_{:016x}", home_instance_hash(home))
}

#[cfg(any(windows, test))]
fn window_title_for_home(home: &Path) -> String {
    format!("EvaTrayWindow_{:016x}", home_instance_hash(home))
}

#[cfg(any(windows, test))]
fn split_hash_wparam_lparam(hash: u64) -> (usize, isize) {
    let lo = (hash & 0xFFFF_FFFF) as usize;
    let hi = ((hash >> 32) & 0xFFFF_FFFF) as isize;
    (lo, hi)
}

#[cfg(any(windows, test))]
fn format_status_label(state: DaemonState, addr: &str) -> String {
    match state {
        DaemonState::Running => format!("Status: Running ({addr})"),
        DaemonState::Starting => "Status: Starting...".to_string(),
        DaemonState::Restarting => "Status: Restarting...".to_string(),
        DaemonState::Stopped => format!("Status: Stopped ({addr})"),
    }
}

#[cfg(any(windows, test))]
fn format_tooltip(state: DaemonState, addr: &str) -> String {
    match state {
        DaemonState::Running => format!("Eva - Running ({addr})"),
        DaemonState::Starting => "Eva - Starting...".to_string(),
        DaemonState::Restarting => "Eva - Restarting...".to_string(),
        DaemonState::Stopped => format!("Eva - Stopped ({addr})"),
    }
}

#[cfg(any(windows, test))]
fn resolve_socket_addr(host: &str, port: u16) -> Option<SocketAddr> {
    (host, port).to_socket_addrs().ok()?.next()
}

#[cfg(any(windows, test))]
fn parse_health_data_dir(body: &str) -> Option<String> {
    let doc: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    doc.get("data_dir")
        .or_else(|| doc.get("eva_home"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(any(windows, test))]
fn probe_daemon_health(host: &str, port: u16, timeout: Duration) -> HealthProbe {
    let Some(addr) = resolve_socket_addr(host, port) else {
        return HealthProbe::Unhealthy;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
        return HealthProbe::Unhealthy;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let host_header = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let request = format!(
        "GET /api/health HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return HealthProbe::Unhealthy;
    }
    let _ = stream.flush();

    let mut raw = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if raw.len() >= 16_384 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    if raw.is_empty() {
        return HealthProbe::Unhealthy;
    }

    let text = String::from_utf8_lossy(&raw);
    let (head, body) = match text.split_once("\r\n\r\n") {
        Some((h, b)) => (h, b),
        None => match text.split_once("\n\n") {
            Some((h, b)) => (h, b),
            None => (text.as_ref(), ""),
        },
    };
    let status_line = head.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse::<u16>().ok());

    match status_code {
        Some(200..=399) => HealthProbe::Healthy {
            data_dir: parse_health_data_dir(body),
        },
        _ => HealthProbe::Unhealthy,
    }
}

#[cfg(windows)]
fn paths_match(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let abs = fs::canonicalize(p)
            .or_else(|_| std::path::absolute(p))
            .unwrap_or_else(|_| p.to_path_buf());
        let raw = abs.to_string_lossy();
        let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        let mut out = stripped.replace('/', "\\");
        while out.len() > 3 && out.ends_with('\\') {
            out.pop();
        }
        out.to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

#[cfg(any(windows, test))]
fn parse_netstat_listening_pids(stdout: &str, port: u16) -> Vec<u32> {
    let suffix = format!(":{port}");
    let mut pids = Vec::new();
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 {
            continue;
        }
        if !parts[0].eq_ignore_ascii_case("TCP") {
            continue;
        }
        if !parts[1].ends_with(&suffix) {
            continue;
        }
        if !parts[3].eq_ignore_ascii_case("LISTENING") {
            continue;
        }
        if let Ok(pid) = parts[4].parse::<u32>() {
            if pid > 0 && !pids.contains(&pid) {
                pids.push(pid);
            }
        }
    }
    pids
}

/// Render Eva's 32x32 BGRA icon buffer programmatically with 4x4 supersampled anti-aliasing:
/// a dark rounded tile (`#141b1e`) with a subtle rim (`#24333a`), Eva's signature teal
/// (`#4fd1c5`) geometric lowercase "e" mark, and a bright teal spark accent (`#81e6d9`).
#[cfg(any(windows, test))]
fn render_eva_icon_bgra() -> [u8; ICON_SIZE * ICON_SIZE * 4] {
    const BG: (f32, f32, f32) = (0x14 as f32, 0x1b as f32, 0x1e as f32);
    const RIM: (f32, f32, f32) = (0x24 as f32, 0x33 as f32, 0x3a as f32);
    const TEAL: (f32, f32, f32) = (0x4f as f32, 0xd1 as f32, 0xc5 as f32);
    const SPARK: (f32, f32, f32) = (0x81 as f32, 0xe6 as f32, 0xd9 as f32);

    fn sd_rounded_box(px: f32, py: f32, half: f32, radius: f32) -> f32 {
        let qx = px.abs() - (half - radius);
        let qy = py.abs() - (half - radius);
        let out_dist = (qx.max(0.0).hypot(qy.max(0.0))) - radius;
        let in_dist = qx.max(qy).min(0.0);
        out_dist + in_dist
    }

    fn is_e_glyph(x: f32, y: f32) -> bool {
        let cx = 15.2f32;
        let cy = 16.8f32;
        let dx = x - cx;
        let dy = y - cy;
        let r = dx.hypot(dy);

        // Outer circular bowl of geometric lowercase "e" with lower-right aperture.
        if (5.15..=8.65).contains(&r) {
            let angle = dy.atan2(dx);
            let in_opening = angle > 0.14 && angle < 0.86;
            if !in_opening {
                return true;
            }
        }

        // Crisp horizontal crossbar spanning from inner-left to outer-right edge.
        if (15.1..=18.1).contains(&y) && x >= cx - 7.8 && x <= cx + 8.55 && r <= 8.65 {
            return true;
        }

        false
    }

    fn is_spark(x: f32, y: f32) -> bool {
        // Small 4-point diamond spark at top-right of the tile.
        let sx = x - 24.0;
        let sy = y - 8.2;
        let manhattan = sx.abs() + sy.abs();
        let euclid = sx.hypot(sy);
        manhattan <= 2.9 || euclid <= 1.75
    }

    let mut out = [0u8; ICON_SIZE * ICON_SIZE * 4];
    const SUB: usize = 4;
    let inv_samples = 1.0 / (SUB * SUB) as f32;

    for py in 0..ICON_SIZE {
        for px in 0..ICON_SIZE {
            let mut sum_r = 0.0f32;
            let mut sum_g = 0.0f32;
            let mut sum_b = 0.0f32;
            let mut sum_a = 0.0f32;

            for sy in 0..SUB {
                for sx in 0..SUB {
                    let x = px as f32 + (sx as f32 + 0.5) / SUB as f32;
                    let y = py as f32 + (sy as f32 + 0.5) / SUB as f32;

                    let sd = sd_rounded_box(x - 16.0, y - 16.0, 15.0, 7.0);
                    if sd > 0.0 {
                        continue;
                    }
                    let (r, g, b) = if is_spark(x, y) {
                        SPARK
                    } else if is_e_glyph(x, y) {
                        TEAL
                    } else if sd > -1.25 {
                        RIM
                    } else {
                        BG
                    };
                    sum_r += r;
                    sum_g += g;
                    sum_b += b;
                    sum_a += 1.0;
                }
            }

            let idx = (py * ICON_SIZE + px) * 4;
            if sum_a > 0.0 {
                // Non-premultiplied BGRA for Win32 32bpp HICON (`CreateIconIndirect`).
                let r = (sum_r / sum_a).round().clamp(0.0, 255.0) as u8;
                let g = (sum_g / sum_a).round().clamp(0.0, 255.0) as u8;
                let b = (sum_b / sum_a).round().clamp(0.0, 255.0) as u8;
                let a = (sum_a * inv_samples * 255.0).round().clamp(0.0, 255.0) as u8;
                out[idx] = b;
                out[idx + 1] = g;
                out[idx + 2] = r;
                out[idx + 3] = a;
            }
        }
    }

    out
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    let args = match parse_tray_args(env::args().skip(1)) {
        Ok(a) => a,
        Err(msg) => {
            eprintln!("eva-tray: {msg}");
            return ExitCode::from(2);
        }
    };
    if args.show_version {
        println!("eva-tray {PKG_VERSION}");
        return ExitCode::SUCCESS;
    }
    if args.show_help {
        println!(
            "eva-tray {PKG_VERSION} — Windows system tray launcher for Eva\n\n\
             Usage: eva-tray [--home <DIR>] [--no-open]\n\n\
             On Linux and macOS, run `eva open --app --start` instead."
        );
        return ExitCode::SUCCESS;
    }
    eprintln!("eva-tray is a Windows system tray program. Run `eva open --app --start` on this platform.");
    ExitCode::from(1)
}

#[cfg(windows)]
fn main() -> ExitCode {
    let args = match parse_tray_args(env::args().skip(1)) {
        Ok(a) => a,
        Err(_) => return ExitCode::from(2),
    };
    if args.show_version || args.show_help {
        return ExitCode::SUCCESS;
    }
    if let Some(folder) = &args.stop_in {
        return replace::stop_in(folder);
    }
    win_tray::run(args)
}

#[cfg(any(windows, test))]
fn first_window_args(home: &Path, page: Option<&str>) -> Vec<std::ffi::OsString> {
    let mut args = vec!["open".into(), "--app".into(), "--home".into(), home.into()];
    if let Some(page) = page {
        args.push("--page".into());
        args.push(page.into());
    }
    args
}

/// A program of Windows itself, from its own folder and without a console window.
#[cfg(windows)]
fn hidden(program: &str) -> std::process::Command {
    let root = env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    without_window(&root.join("System32").join(program))
}

#[cfg(windows)]
fn without_window(program: &Path) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    let mut command = std::process::Command::new(program);
    command.stdin(std::process::Stdio::null()).creation_flags(0x0800_0000);
    command
}

#[cfg(windows)]
#[path = "eva_tray/folder.rs"]
mod folder;

#[cfg(any(windows, test))]
#[path = "eva_tray/replace.rs"]
mod replace;

#[cfg(windows)]
mod win_tray {
    use super::*;
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::thread;
    use std::time::Instant;

    type HWND = *mut c_void;
    type HINSTANCE = *mut c_void;
    type HICON = *mut c_void;
    type HCURSOR = *mut c_void;
    type HBRUSH = *mut c_void;
    type HMENU = *mut c_void;
    type HANDLE = *mut c_void;
    type HDC = *mut c_void;
    type HBITMAP = *mut c_void;
    type HGDIOBJ = *mut c_void;
    type WPARAM = usize;
    type LPARAM = isize;
    type LRESULT = isize;
    type BOOL = i32;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    const ERROR_ALREADY_EXISTS: u32 = 183;

    const WM_NULL: u32 = 0x0000;
    const WM_DESTROY: u32 = 0x0002;
    const WM_QUERYENDSESSION: u32 = 0x0011;
    const WM_ENDSESSION: u32 = 0x0016;
    const WM_CONTEXTMENU: u32 = 0x007B;
    const WM_TIMER: u32 = 0x0113;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_LBUTTONDBLCLK: u32 = 0x0203;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_APP: u32 = 0x8000;
    const WM_APP_TRAY: u32 = WM_APP + 1;
    const WM_APP_REFRESH_TIP: u32 = WM_APP + 2;

    const HWND_BROADCAST: HWND = 0xFFFF as HWND;
    const WS_OVERLAPPED: u32 = 0x0000_0000;

    const NIM_ADD: u32 = 0x0000_0000;
    const NIM_MODIFY: u32 = 0x0000_0001;
    const NIM_DELETE: u32 = 0x0000_0002;

    const NIF_MESSAGE: u32 = 0x0000_0001;
    const NIF_ICON: u32 = 0x0000_0002;
    const NIF_TIP: u32 = 0x0000_0004;

    const MF_STRING: u32 = 0x0000_0000;
    const MF_GRAYED: u32 = 0x0000_0001;
    const MF_DISABLED: u32 = 0x0000_0002;
    const MF_SEPARATOR: u32 = 0x0000_0800;

    const TPM_LEFTALIGN: u32 = 0x0000;
    const TPM_RIGHTBUTTON: u32 = 0x0002;
    const TPM_BOTTOMALIGN: u32 = 0x0020;
    const TPM_RETURNCMD: u32 = 0x0100;

    const SW_SHOWNORMAL: i32 = 1;

    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;

    const TRAY_ICON_ID: u32 = 1;
    const TIMER_HEALTH_POLL: usize = 1;
    const HEALTH_POLL_INTERVAL_MS: u32 = 5_000;

    const ID_OPEN_EVA: usize = 1001;
    const ID_MODELS_ACCOUNTS: usize = 1002;
    const ID_WORK_SESSIONS: usize = 1003;
    const ID_STATUS_LINE: usize = 1004;
    const ID_RESTART_SERVICE: usize = 1005;
    const ID_QUIT_EVA: usize = 1006;
    const ID_ADD_PROJECT: usize = 1007;

    const WAKE_MESSAGE_NAME: &str = "EvaTrayWakeOpen";
    const WINDOW_CLASS_NAME: &str = "EvaTrayHiddenWindowClass";

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct NotifyIconDataW {
        cb_size: u32,
        h_wnd: HWND,
        u_id: u32,
        u_flags: u32,
        u_callback_message: u32,
        h_icon: HICON,
        sz_tip: [u16; 128],
        dw_state: u32,
        dw_state_mask: u32,
        sz_info: [u16; 256],
        u_timeout_or_version: u32,
        sz_info_title: [u16; 64],
        dw_info_flags: u32,
        guid_item: Guid,
        h_balloon_icon: HICON,
    }

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: HWND,
        message: u32,
        w_param: WPARAM,
        l_param: LPARAM,
        time: u32,
        pt: Point,
    }

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: HINSTANCE,
        h_icon: HICON,
        h_cursor: HCURSOR,
        hbr_background: HBRUSH,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: HICON,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct RgbQuad {
        rgb_blue: u8,
        rgb_green: u8,
        rgb_red: u8,
        rgb_reserved: u8,
    }

    #[repr(C)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [RgbQuad; 1],
    }

    #[repr(C)]
    struct IconInfo {
        f_icon: BOOL,
        x_hotspot: u32,
        y_hotspot: u32,
        hbm_mask: HBITMAP,
        hbm_color: HBITMAP,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> HINSTANCE;
        fn CreateMutexW(
            lp_mutex_attributes: *mut c_void,
            b_initial_owner: BOOL,
            lp_name: *const u16,
        ) -> HANDLE;
        fn GetLastError() -> u32;
        fn CloseHandle(h_object: HANDLE) -> BOOL;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(lpwcx: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: HWND,
            h_menu: HMENU,
            h_instance: HINSTANCE,
            lp_param: *mut c_void,
        ) -> HWND;
        fn DestroyWindow(h_wnd: HWND) -> BOOL;
        fn DefWindowProcW(h_wnd: HWND, msg: u32, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
        fn GetMessageW(
            lp_msg: *mut Msg,
            h_wnd: HWND,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
        ) -> BOOL;
        fn TranslateMessage(lp_msg: *const Msg) -> BOOL;
        fn DispatchMessageW(lp_msg: *const Msg) -> LRESULT;
        fn PostQuitMessage(n_exit_code: i32);
        fn PostMessageW(h_wnd: HWND, msg: u32, w_param: WPARAM, l_param: LPARAM) -> BOOL;
        fn RegisterWindowMessageW(lp_string: *const u16) -> u32;
        fn FindWindowW(lp_class_name: *const u16, lp_window_name: *const u16) -> HWND;
        fn MessageBoxW(hwnd: HWND, text: *const u16, caption: *const u16, kind: u32) -> i32;
        fn CreatePopupMenu() -> HMENU;
        fn AppendMenuW(
            h_menu: HMENU,
            u_flags: u32,
            u_id_new_item: usize,
            lp_new_item: *const u16,
        ) -> BOOL;
        fn SetMenuDefaultItem(h_menu: HMENU, u_item: u32, f_by_pos: u32) -> BOOL;
        fn DestroyMenu(h_menu: HMENU) -> BOOL;
        fn SetForegroundWindow(h_wnd: HWND) -> BOOL;
        fn GetCursorPos(lp_point: *mut Point) -> BOOL;
        fn TrackPopupMenu(
            h_menu: HMENU,
            u_flags: u32,
            x: i32,
            y: i32,
            n_reserved: i32,
            h_wnd: HWND,
            prc_rect: *const c_void,
        ) -> BOOL;
        fn SetTimer(
            h_wnd: HWND,
            n_id_event: usize,
            u_elapse: u32,
            lp_timer_func: *const c_void,
        ) -> usize;
        fn KillTimer(h_wnd: HWND, u_id_event: usize) -> BOOL;
        fn GetDC(h_wnd: HWND) -> HDC;
        fn ReleaseDC(h_wnd: HWND, h_dc: HDC) -> i32;
        fn CreateIconIndirect(p_icon_info: *const IconInfo) -> HICON;
        fn DestroyIcon(h_icon: HICON) -> BOOL;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateDIBSection(
            hdc: HDC,
            pbmi: *const BitmapInfo,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: HANDLE,
            offset: u32,
        ) -> HBITMAP;
        fn CreateBitmap(
            n_width: i32,
            n_height: i32,
            n_planes: u32,
            n_bit_count: u32,
            lp_bits: *const c_void,
        ) -> HBITMAP;
        fn DeleteObject(ho: HGDIOBJ) -> BOOL;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(dw_message: u32, lp_data: *const NotifyIconDataW) -> BOOL;
        fn ShellExecuteW(
            hwnd: HWND,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> HINSTANCE;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn copy_wide_into(dst: &mut [u16], text: &str) {
        dst.fill(0);
        if dst.is_empty() {
            return;
        }
        let max_len = dst.len() - 1;
        for (i, unit) in std::ffi::OsStr::new(text).encode_wide().take(max_len).enumerate() {
            dst[i] = unit;
        }
    }

    pub(super) fn create_eva_icon() -> Option<HICON> {
        let pixels = render_eva_icon_bgra();
        unsafe {
            let hdc = GetDC(null_mut());
            let bmi = BitmapInfo {
                bmi_header: BitmapInfoHeader {
                    bi_size: size_of::<BitmapInfoHeader>() as u32,
                    bi_width: ICON_SIZE as i32,
                    bi_height: -(ICON_SIZE as i32), // top-down DIB
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    bi_size_image: 0,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                bmi_colors: [RgbQuad {
                    rgb_blue: 0,
                    rgb_green: 0,
                    rgb_red: 0,
                    rgb_reserved: 0,
                }],
            };
            let mut bits: *mut c_void = null_mut();
            let hbm_color = CreateDIBSection(
                hdc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                null_mut(),
                0,
            );
            if !hdc.is_null() {
                ReleaseDC(null_mut(), hdc);
            }
            if hbm_color.is_null() || bits.is_null() {
                if !hbm_color.is_null() {
                    DeleteObject(hbm_color);
                }
                return None;
            }
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());

            // 1bpp all-zero mask lets Windows alpha-blend the 32bpp DIB cleanly.
            let mask_bytes = [0u8; (ICON_SIZE / 8) * ICON_SIZE];
            let hbm_mask = CreateBitmap(
                ICON_SIZE as i32,
                ICON_SIZE as i32,
                1,
                1,
                mask_bytes.as_ptr() as *const c_void,
            );
            if hbm_mask.is_null() {
                DeleteObject(hbm_color);
                return None;
            }

            let info = IconInfo {
                f_icon: 1,
                x_hotspot: 0,
                y_hotspot: 0,
                hbm_mask,
                hbm_color,
            };
            let icon = CreateIconIndirect(&info);
            DeleteObject(hbm_color);
            DeleteObject(hbm_mask);
            if icon.is_null() {
                None
            } else {
                Some(icon)
            }
        }
    }

    pub(super) fn destroy_icon(icon: HICON) {
        if !icon.is_null() {
            unsafe {
                DestroyIcon(icon);
            }
        }
    }

    fn resolve_daemon_bin() -> PathBuf {
        if let Ok(exe) = env::current_exe() {
            if let Some(dir) = exe.parent() {
                let candidate = dir.join("eva-d.exe");
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
        PathBuf::from("eva-d.exe")
    }

    fn fixed_paths_disabled() -> bool {
        env::var("EVA_NO_FIXED_PATHS").ok().is_some_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
        })
    }

    fn find_app_browser() -> Option<PathBuf> {
        if !fixed_paths_disabled() {
            let mut candidates: Vec<PathBuf> = Vec::new();
            let pf = env::var_os("ProgramFiles").map(PathBuf::from);
            let pf86 = env::var_os("ProgramFiles(x86)").map(PathBuf::from);
            let local = env::var_os("LOCALAPPDATA").map(PathBuf::from);

            // Prefer Chromium-family browsers with `--app=` support (Brave / Chrome / Edge / Vivaldi).
            for root in [&pf, &local, &pf86].into_iter().flatten() {
                candidates.push(root.join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
            }
            for root in [&pf, &local, &pf86].into_iter().flatten() {
                candidates.push(root.join(r"Google\Chrome\Application\chrome.exe"));
            }
            for root in [&pf86, &pf].into_iter().flatten() {
                candidates.push(root.join(r"Microsoft\Edge\Application\msedge.exe"));
            }
            for root in [&local, &pf, &pf86].into_iter().flatten() {
                candidates.push(root.join(r"Vivaldi\Application\vivaldi.exe"));
            }

            // Standard hardcoded fallbacks in case env vars are absent.
            for fallback in [
                r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            ] {
                candidates.push(PathBuf::from(fallback));
            }

            for candidate in candidates {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }

        // Check PATH for any Chromium-based browser binary.
        if let Some(path_var) = env::var_os("PATH") {
            for dir in env::split_paths(&path_var) {
                for name in ["brave.exe", "chrome.exe", "msedge.exe", "chromium.exe", "vivaldi.exe"] {
                    let candidate = dir.join(name);
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }

        None
    }

    fn open_url_in_app_window(url: &str) {
        if let Some(browser) = find_app_browser() {
            let mut cmd = Command::new(&browser);
            cmd.arg(format!("--app={url}"))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW);
            if cmd.spawn().is_ok() {
                return;
            }
        }

        // Fall back to ShellExecuteW default browser — zero cmd.exe console flash.
        let verb = to_wide("open");
        let target = to_wide(url);
        unsafe {
            ShellExecuteW(
                null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            );
        }
    }

    fn beside_me(program: &str) -> PathBuf {
        env::current_exe().map(|me| me.with_file_name(program)).unwrap_or_default()
    }

    /// A new Eva gets her settings first, with the usual answers of `eva setup`.
    fn set_up_if_new(home: &Path) {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        if !eva_setup::is_new(home) {
            return;
        }
        // Starting at sign-in is this program's job, not a task's: a task would show a console.
        let _ = without_window(&beside_me("eva.exe"))
            .args(["setup", "--yes", "--json", "--no-autostart"])
            .env("EVA_HOME", home)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !eva_setup::is_new(home) {
            eva_setup::expect_first_open(home);
        }
    }

    fn open_page(home: &Path, addr: &ResolvedAddress, page: Option<&str>) {
        // `eva open` fetches the one-time link that signs the very first window in.
        if eva_setup::first_open_is_due(home) {
            let opened = without_window(&beside_me("eva.exe"))
                .args(first_window_args(home, page))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if opened.is_ok_and(|status| status.success()) {
                return;
            }
        }
        open_url_in_app_window(&addr.app_url(page));
    }

    /// Give Eva's notifications their name, icon and link, unless the installer has done so.
    fn tell_windows_about_eva(home: &Path) {
        let icon = home.join("eva-icon.png");
        if !icon.is_file() && fs::write(&icon, include_bytes!("../../../../brand/png/eva-192.png")).is_err() {
            return;
        }
        let Ok(me) = env::current_exe() else { return };
        let _ = eva_setup::windows_app::register_app(&me, own_home(home), &icon);
    }

    /// The data folder, when it is not the one that every program looks in by itself.
    fn own_home(home: &Path) -> Option<&Path> {
        let usual = env::var_os("USERPROFILE").map(|user| PathBuf::from(user).join(".eva-runtime"));
        (!usual.is_some_and(|usual| paths_match(&usual, home))).then_some(home)
    }

    fn is_pid_eva_daemon(pid: u32) -> bool {
        let Ok(out) = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .stdin(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        else {
            return false;
        };
        if !out.status.success() {
            return false;
        }
        let line = String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if !line.starts_with('"') {
            return false;
        }
        let image = line
            .split(',')
            .next()
            .unwrap_or("")
            .trim_matches('"');
        image.eq_ignore_ascii_case("eva-d.exe") || image.eq_ignore_ascii_case("eva-d")
    }

    fn terminate_pid_tree(pid: u32) {
        if pid == 0 || pid == std::process::id() {
            return;
        }
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }

    fn stop_owned_child(mut child: Child, home: &Path) {
        let pid = child.id();
        if matches!(child.try_wait(), Ok(Some(_))) {
            remove_pid_file_if_matches(home, pid);
            return;
        }
        terminate_pid_tree(pid);
        let _ = child.kill();
        let _ = child.wait();
        remove_pid_file_if_matches(home, pid);
    }

    fn write_pid_file(home: &Path, pid: u32) {
        if home.is_dir() {
            let _ = fs::write(home.join(PID_FILE_NAME), format!("{pid}\n"));
        }
    }

    fn remove_pid_file_if_matches(home: &Path, pid: u32) {
        let pid_path = home.join(PID_FILE_NAME);
        if let Ok(raw) = fs::read_to_string(&pid_path) {
            if raw.trim().parse::<u32>().ok() == Some(pid) {
                let _ = fs::remove_file(&pid_path);
            }
        }
    }

    fn find_local_eva_d_pid_for_port(port: u16) -> Option<u32> {
        let out = Command::new("netstat")
            .args(["-ano", "-p", "TCP"])
            .stdin(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        parse_netstat_listening_pids(&stdout, port)
            .into_iter()
            .find(|&pid| is_pid_eva_daemon(pid))
    }

    struct SupervisorState {
        status: DaemonState,
        addr: ResolvedAddress,
        owned_daemon: Option<Child>,
        health_poll_in_flight: bool,
        action_in_flight: bool,
        last_open_at: Option<Instant>,
    }

    struct TrayApp {
        home: PathBuf,
        home_hash: u64,
        daemon_bin: PathBuf,
        wake_msg: u32,
        taskbar_created_msg: u32,
        hicon: AtomicUsize,
        hwnd: AtomicUsize,
        shutting_down: AtomicBool,
        menu_open: AtomicBool,
        state: Mutex<SupervisorState>,
    }

    static TRAY_APP: OnceLock<Arc<TrayApp>> = OnceLock::new();

    impl TrayApp {
        fn hwnd(&self) -> HWND {
            self.hwnd.load(Ordering::Acquire) as HWND
        }

        fn hicon(&self) -> HICON {
            self.hicon.load(Ordering::Acquire) as HICON
        }

        fn post_refresh_tip(&self) {
            let hwnd = self.hwnd();
            if !hwnd.is_null() && !self.shutting_down.load(Ordering::Acquire) {
                unsafe {
                    PostMessageW(hwnd, WM_APP_REFRESH_TIP, 0, 0);
                }
            }
        }

        fn notify_icon_data(&self, hwnd: HWND) -> NotifyIconDataW {
            let (status, display_addr) = {
                let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                (st.status, st.addr.display_addr.clone())
            };
            let tip = format_tooltip(status, &display_addr);
            let mut nid: NotifyIconDataW = unsafe { zeroed() };
            nid.cb_size = size_of::<NotifyIconDataW>() as u32;
            nid.h_wnd = hwnd;
            nid.u_id = TRAY_ICON_ID;
            nid.u_flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.u_callback_message = WM_APP_TRAY;
            nid.h_icon = self.hicon();
            copy_wide_into(&mut nid.sz_tip, &tip);
            nid
        }

        fn add_tray_icon(&self, hwnd: HWND) {
            let nid = self.notify_icon_data(hwnd);
            unsafe {
                Shell_NotifyIconW(NIM_ADD, &nid);
            }
        }

        fn update_tray_icon(&self, hwnd: HWND) {
            let nid = self.notify_icon_data(hwnd);
            unsafe {
                Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
        }

        fn delete_tray_icon(&self, hwnd: HWND) {
            let mut nid: NotifyIconDataW = unsafe { zeroed() };
            nid.cb_size = size_of::<NotifyIconDataW>() as u32;
            nid.h_wnd = hwnd;
            nid.u_id = TRAY_ICON_ID;
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &nid);
            }
        }

        fn spawn_hidden_daemon(&self) -> Option<Child> {
            let mut cmd = Command::new(&self.daemon_bin);
            cmd.arg("--home")
                .arg(&self.home)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
            cmd.spawn().ok()
        }

        /// Ensure `eva-d.exe` is answering `/api/health`, spawning a hidden instance if needed.
        fn ensure_daemon_running(self: &Arc<Self>) -> ResolvedAddress {
            set_up_if_new(&self.home);
            let addr = current_address(&self.home);
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.addr = addr.clone();
            }

            if matches!(
                probe_daemon_health(&addr.connect_host, addr.port, Duration::from_millis(800)),
                HealthProbe::Healthy { .. }
            ) {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.status = DaemonState::Running;
                drop(st);
                self.post_refresh_tip();
                return addr;
            }

            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.status = DaemonState::Starting;
                // Reap any previously exited owned child before spawning a new one.
                if let Some(child) = st.owned_daemon.as_mut() {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        st.owned_daemon = None;
                    }
                }
            }
            self.post_refresh_tip();

            if !self.shutting_down.load(Ordering::Acquire) {
                let needs_spawn = {
                    let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.owned_daemon.is_none()
                };
                if needs_spawn {
                    if let Some(child) = self.spawn_hidden_daemon() {
                        let pid = child.id();
                        if self.shutting_down.load(Ordering::Acquire) {
                            stop_owned_child(child, &self.home);
                            return addr;
                        }
                        write_pid_file(&self.home, pid);
                        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.owned_daemon = Some(child);
                    }
                }
            }

            // Wait cleanly until `/api/health` answers (up to ~15s).
            let deadline = Instant::now() + Duration::from_secs(15);
            let mut healthy = false;
            while Instant::now() < deadline && !self.shutting_down.load(Ordering::Acquire) {
                if matches!(
                    probe_daemon_health(&addr.connect_host, addr.port, Duration::from_millis(500)),
                    HealthProbe::Healthy { .. }
                ) {
                    healthy = true;
                    break;
                }
                // Stop waiting early if our owned daemon exited immediately.
                let exited = {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(child) = st.owned_daemon.as_mut() {
                        if matches!(child.try_wait(), Ok(Some(_))) {
                            st.owned_daemon = None;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if exited {
                    break;
                }
                thread::sleep(Duration::from_millis(150));
            }

            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.status = if healthy {
                    DaemonState::Running
                } else {
                    DaemonState::Stopped
                };
            }
            self.post_refresh_tip();
            addr
        }

        fn trigger_open(self: &Arc<Self>, fragment: Option<&'static str>, debounce: bool) {
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if debounce {
                    if let Some(prev) = st.last_open_at {
                        if prev.elapsed() < Duration::from_millis(700) {
                            return;
                        }
                    }
                }
                st.last_open_at = Some(Instant::now());
            }

            let app = Arc::clone(self);
            thread::spawn(move || {
                let addr = app.ensure_daemon_running();
                if !app.shutting_down.load(Ordering::Acquire) {
                    open_page(&app.home, &addr, fragment);
                }
            });
        }

        fn trigger_restart(self: &Arc<Self>) {
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if st.action_in_flight {
                    return;
                }
                st.action_in_flight = true;
                st.status = DaemonState::Restarting;
            }
            self.post_refresh_tip();

            let app = Arc::clone(self);
            thread::spawn(move || {
                let addr = current_address(&app.home);

                // 1. Stop our own supervised child if present.
                let owned = {
                    let mut st = app.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.owned_daemon.take()
                };
                if let Some(child) = owned {
                    stop_owned_child(child, &app.home);
                } else if let HealthProbe::Healthy { data_dir } =
                    probe_daemon_health(&addr.connect_host, addr.port, Duration::from_millis(800))
                {
                    // 2. If another local eva-d for THIS same data folder is running, stop it safely.
                    let belongs_to_us = match data_dir.as_deref() {
                        Some(reported) => paths_match(Path::new(reported), &app.home),
                        None => app.home.join(CONFIG_FILE_NAME).is_file(),
                    };
                    if belongs_to_us {
                        let pid_path = app.home.join(PID_FILE_NAME);
                        if let Ok(raw) = fs::read_to_string(&pid_path) {
                            if let Ok(pid) = raw.trim().parse::<u32>() {
                                if is_pid_eva_daemon(pid) {
                                    terminate_pid_tree(pid);
                                    let _ = fs::remove_file(&pid_path);
                                }
                            }
                        }
                        if matches!(
                            probe_daemon_health(
                                &addr.connect_host,
                                addr.port,
                                Duration::from_millis(400),
                            ),
                            HealthProbe::Healthy { .. }
                        ) {
                            if let Some(pid) = find_local_eva_d_pid_for_port(addr.port) {
                                terminate_pid_tree(pid);
                            }
                        }
                    }
                }

                // Wait briefly for the port to close before starting the fresh instance.
                let wait_stop = Instant::now() + Duration::from_secs(3);
                while Instant::now() < wait_stop && !app.shutting_down.load(Ordering::Acquire) {
                    if matches!(
                        probe_daemon_health(
                            &addr.connect_host,
                            addr.port,
                            Duration::from_millis(250),
                        ),
                        HealthProbe::Unhealthy
                    ) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(120));
                }

                if !app.shutting_down.load(Ordering::Acquire) {
                    let _ = app.ensure_daemon_running();
                }

                let mut st = app.state.lock().unwrap_or_else(|e| e.into_inner());
                st.action_in_flight = false;
            });
        }

        fn trigger_background_health_poll(self: &Arc<Self>) {
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if st.health_poll_in_flight || st.action_in_flight {
                    return;
                }
                if matches!(st.status, DaemonState::Starting | DaemonState::Restarting) {
                    return;
                }
                st.health_poll_in_flight = true;
            }

            let app = Arc::clone(self);
            thread::spawn(move || {
                let addr = current_address(&app.home);
                let healthy = matches!(
                    probe_daemon_health(&addr.connect_host, addr.port, Duration::from_millis(700)),
                    HealthProbe::Healthy { .. }
                );
                let changed = {
                    let mut st = app.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.health_poll_in_flight = false;
                    let new_status = if healthy {
                        DaemonState::Running
                    } else {
                        DaemonState::Stopped
                    };
                    let changed = st.status != new_status || st.addr != addr;
                    st.status = new_status;
                    st.addr = addr;
                    changed
                };
                if changed {
                    app.post_refresh_tip();
                }
            });
        }

        fn shutdown(&self, hwnd: HWND) {
            if self.shutting_down.swap(true, Ordering::SeqCst) {
                return;
            }
            unsafe {
                KillTimer(hwnd, TIMER_HEALTH_POLL);
            }
            self.delete_tray_icon(hwnd);
            let owned = {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.owned_daemon.take()
            };
            if let Some(child) = owned {
                stop_owned_child(child, &self.home);
            }
        }

        fn add_project(self: &Arc<Self>, hwnd: HWND) {
            let folder = match folder::choose(hwnd as isize) {
                Ok(Some(folder)) => folder,
                Ok(None) => return,
                Err(_) => {
                    self.project_error("Windows could not open the folder picker. Use eva project add from a terminal.");
                    return;
                }
            };
            if self.shutting_down.load(Ordering::Acquire) {
                return;
            }
            let app = Arc::clone(self);
            thread::spawn(move || {
                let result = folder::register(&app.home, &folder);
                if !app.shutting_down.load(Ordering::Acquire) {
                    match result {
                        Ok(()) => app.trigger_open(Some("#/work"), false),
                        Err(message) => app.project_error(&message),
                    }
                }
            });
        }

        fn project_error(&self, message: &str) {
            unsafe {
                MessageBoxW(self.hwnd(), to_wide(message).as_ptr(), to_wide("Add project").as_ptr(), 0x30);
            }
        }

        fn show_context_menu(self: &Arc<Self>, hwnd: HWND) {
            if self.menu_open.swap(true, Ordering::SeqCst) {
                return;
            }
            let (status, display_addr, restarting) = {
                let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                (
                    st.status,
                    st.addr.display_addr.clone(),
                    st.status == DaemonState::Restarting,
                )
            };
            let status_text = format_status_label(status, &display_addr);

            unsafe {
                let menu = CreatePopupMenu();
                if menu.is_null() {
                    self.menu_open.store(false, Ordering::SeqCst);
                    return;
                }

                let open_lbl = to_wide("Open Eva");
                let models_lbl = to_wide("Models & Accounts");
                let work_lbl = to_wide("Work Sessions");
                let status_lbl = to_wide(&status_text);
                let restart_lbl = to_wide("Restart Eva service");
                let quit_lbl = to_wide("Quit Eva");

                AppendMenuW(menu, MF_STRING, ID_OPEN_EVA, open_lbl.as_ptr());
                SetMenuDefaultItem(menu, ID_OPEN_EVA as u32, 0);
                AppendMenuW(menu, MF_STRING, ID_MODELS_ACCOUNTS, models_lbl.as_ptr());
                AppendMenuW(menu, MF_STRING, ID_WORK_SESSIONS, work_lbl.as_ptr());
                if status == DaemonState::Running && self.home.join(eva_local::windows_projects::LOCATOR).is_file() {
                    AppendMenuW(menu, MF_STRING, ID_ADD_PROJECT, to_wide("Add project folder…").as_ptr());
                }
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
                AppendMenuW(
                    menu,
                    MF_STRING | MF_GRAYED | MF_DISABLED,
                    ID_STATUS_LINE,
                    status_lbl.as_ptr(),
                );
                let restart_flags = if restarting {
                    MF_STRING | MF_GRAYED | MF_DISABLED
                } else {
                    MF_STRING
                };
                AppendMenuW(menu, restart_flags, ID_RESTART_SERVICE, restart_lbl.as_ptr());
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
                AppendMenuW(menu, MF_STRING, ID_QUIT_EVA, quit_lbl.as_ptr());

                let mut pt = Point { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                // Required by Win32 so clicking outside closes the popup menu properly.
                SetForegroundWindow(hwnd);
                let chosen = TrackPopupMenu(
                    menu,
                    TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN | TPM_RETURNCMD,
                    pt.x,
                    pt.y,
                    0,
                    hwnd,
                    null(),
                ) as usize;
                PostMessageW(hwnd, WM_NULL, 0, 0);
                DestroyMenu(menu);
                match chosen {
                    ID_OPEN_EVA => self.trigger_open(None, false),
                    ID_MODELS_ACCOUNTS => self.trigger_open(Some("#/models"), false),
                    ID_WORK_SESSIONS => self.trigger_open(Some("#/work"), false),
                    ID_ADD_PROJECT => self.add_project(hwnd),
                    ID_RESTART_SERVICE => self.trigger_restart(),
                    ID_QUIT_EVA => {
                        DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                self.menu_open.store(false, Ordering::SeqCst);
            }
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        let Some(app) = TRAY_APP.get() else {
            return DefWindowProcW(hwnd, msg, w_param, l_param);
        };

        if msg == WM_APP_TRAY {
            let event = (l_param as u32) & 0xFFFF;
            match event {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    app.trigger_open(None, true);
                    return 0;
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    app.show_context_menu(hwnd);
                    return 0;
                }
                _ => return 0,
            }
        }

        if msg == WM_APP_REFRESH_TIP {
            app.update_tray_icon(hwnd);
            return 0;
        }

        if msg == WM_TIMER && w_param == TIMER_HEALTH_POLL {
            app.trigger_background_health_poll();
            return 0;
        }

        if app.taskbar_created_msg != 0 && msg == app.taskbar_created_msg {
            app.add_tray_icon(hwnd);
            return 0;
        }

        if app.wake_msg != 0 && msg == app.wake_msg {
            let (expected_w, expected_l) = split_hash_wparam_lparam(app.home_hash);
            if w_param == expected_w && l_param == expected_l {
                app.trigger_open(None, true);
            }
            return 0;
        }

        match msg {
            WM_QUERYENDSESSION => 1,
            WM_ENDSESSION => {
                if w_param != 0 {
                    app.shutdown(hwnd);
                }
                0
            }
            WM_DESTROY => {
                app.shutdown(hwnd);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w_param, l_param),
        }
    }

    fn wake_existing_instance(home: &Path, wake_msg: u32, hash: u64) {
        if wake_msg == 0 {
            return;
        }
        let class_w = to_wide(WINDOW_CLASS_NAME);
        let title_w = to_wide(&window_title_for_home(home));
        let (wp, lp) = split_hash_wparam_lparam(hash);

        // Retry briefly in case the first instance acquired the mutex milliseconds ago.
        for _ in 0..10 {
            let existing = unsafe { FindWindowW(class_w.as_ptr(), title_w.as_ptr()) };
            if !existing.is_null() {
                unsafe {
                    PostMessageW(existing, wake_msg, wp, lp);
                }
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }

        // Fallback broadcast filtered by (wparam, lparam) matching this home hash.
        unsafe {
            PostMessageW(HWND_BROADCAST, wake_msg, wp, lp);
        }
    }

    // Keep the per-home wake protocol compatible with previous releases, but
    // permit just one tray per Windows logon. A distinct home must never
    // silently open or take over the other home's dashboard.
    struct TraySlot(HANDLE);
    impl Drop for TraySlot {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0); }
        }
    }

    fn claim_tray_slot(name: &str) -> Result<Option<TraySlot>, ()> {
        let name = to_wide(name);
        let handle = unsafe { CreateMutexW(null_mut(), 0, name.as_ptr()) };
        if handle.is_null() { return Err(()); }
        let occupied = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let slot = TraySlot(handle);
        Ok((!occupied).then_some(slot))
    }

    pub(super) fn run(args: TrayArgs) -> ExitCode {
        let home = resolve_home_dir(args.home);
        if args.page.is_some() {
            // While Eva answers, a pressed notification needs only a window and no second tray.
            let addr = current_address(&home);
            if matches!(
                probe_daemon_health(&addr.connect_host, addr.port, Duration::from_millis(800)),
                HealthProbe::Healthy { .. }
            ) {
                open_page(&home, &addr, args.page.as_deref());
                return ExitCode::SUCCESS;
            }
        }
        let home_hash = home_instance_hash(&home);
        let mutex_w = to_wide(&mutex_name_for_home(&home));
        let wake_msg = unsafe { RegisterWindowMessageW(to_wide(WAKE_MESSAGE_NAME).as_ptr()) };

        let mutex_handle = unsafe { CreateMutexW(null_mut(), 1, mutex_w.as_ptr()) };
        if mutex_handle.is_null() {
            return ExitCode::from(1);
        }
        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already_exists {
            unsafe {
                CloseHandle(mutex_handle);
            }
            if !args.no_open {
                wake_existing_instance(&home, wake_msg, home_hash);
            }
            return ExitCode::SUCCESS;
        }

        let slot = claim_tray_slot("Local\\EvaWorkspaceInteractiveTray");
        let existing_window = unsafe {
            !FindWindowW(to_wide(WINDOW_CLASS_NAME).as_ptr(), std::ptr::null()).is_null()
        };
        let _slot = match slot {
            Ok(Some(guard)) if !existing_window => guard,
            other => {
                unsafe { CloseHandle(mutex_handle); }
                if !args.no_open {
                    let message = if other.is_err() {
                        "Windows could not verify the running Eva tray. Check Eva service status."
                    } else {
                        "Eva is already running with another data folder. Use the existing tray, or quit it before switching folders."
                    };
                    unsafe {
                        MessageBoxW(null_mut(), to_wide(message).as_ptr(), to_wide("Eva").as_ptr(), 0x40);
                    }
                }
                return ExitCode::from(2);
            }
        };
        let taskbar_created_msg =
            unsafe { RegisterWindowMessageW(to_wide("TaskbarCreated").as_ptr()) };
        let hicon = create_eva_icon().unwrap_or(null_mut());
        let addr = current_address(&home);
        let initial_state = if matches!(
            probe_daemon_health(&addr.connect_host, addr.port, Duration::from_millis(250)),
            HealthProbe::Healthy { .. }
        ) {
            DaemonState::Running
        } else {
            DaemonState::Starting
        };

        let app = Arc::new(TrayApp {
            home: home.clone(),
            home_hash,
            daemon_bin: resolve_daemon_bin(),
            wake_msg,
            taskbar_created_msg,
            hicon: AtomicUsize::new(hicon as usize),
            hwnd: AtomicUsize::new(0),
            shutting_down: AtomicBool::new(false),
            menu_open: AtomicBool::new(false),
            state: Mutex::new(SupervisorState {
                status: initial_state,
                addr,
                owned_daemon: None,
                health_poll_in_flight: false,
                action_in_flight: false,
                last_open_at: None,
            }),
        });
        let _ = TRAY_APP.set(Arc::clone(&app));

        let h_instance = unsafe { GetModuleHandleW(null()) };
        let class_w = to_wide(WINDOW_CLASS_NAME);
        let title_w = to_wide(&window_title_for_home(&home));

        let wc = WndClassExW {
            cb_size: size_of::<WndClassExW>() as u32,
            style: 0,
            lpfn_wnd_proc: Some(wnd_proc),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance,
            h_icon: hicon,
            h_cursor: null_mut(),
            hbr_background: null_mut(),
            lpsz_menu_name: null(),
            lpsz_class_name: class_w.as_ptr(),
            h_icon_sm: hicon,
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            destroy_icon(hicon);
            unsafe {
                CloseHandle(mutex_handle);
            }
            return ExitCode::from(1);
        }

        // Hidden top-level window (never shown, NOT HWND_MESSAGE) so we receive
        // `TaskbarCreated` and `WM_QUERYENDSESSION` broadcasts cleanly.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_w.as_ptr(),
                title_w.as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                h_instance,
                null_mut(),
            )
        };
        if hwnd.is_null() {
            destroy_icon(hicon);
            unsafe {
                CloseHandle(mutex_handle);
            }
            return ExitCode::from(1);
        }

        app.hwnd.store(hwnd as usize, Ordering::Release);
        app.add_tray_icon(hwnd);
        unsafe {
            SetTimer(hwnd, TIMER_HEALTH_POLL, HEALTH_POLL_INTERVAL_MS, null());
        }

        // Ensure `eva-d.exe` is running in the background and optionally open Eva right away.
        let open_on_launch = !args.no_open;
        let startup_app = Arc::clone(&app);
        thread::spawn(move || {
            let addr = startup_app.ensure_daemon_running();
            tell_windows_about_eva(&startup_app.home);
            if open_on_launch && !startup_app.shutting_down.load(Ordering::Acquire) {
                let mut st = startup_app.state.lock().unwrap_or_else(|e| e.into_inner());
                st.last_open_at = Some(Instant::now());
                drop(st);
                open_page(&startup_app.home, &addr, args.page.as_deref());
            }
        });

        let mut msg: Msg = unsafe { zeroed() };
        loop {
            let ret = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
            if ret <= 0 {
                break;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        app.shutdown(hwnd);
        destroy_icon(hicon);
        unsafe {
            CloseHandle(mutex_handle);
        }
        ExitCode::SUCCESS
    }

    #[cfg(test)]
    pub(super) fn check_abi_sizes_and_single_instance_mutex(home: &Path) {
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(size_of::<NotifyIconDataW>(), 976);
            assert_eq!(size_of::<Msg>(), 48);
            assert_eq!(size_of::<BitmapInfoHeader>(), 40);
            assert_eq!(size_of::<IconInfo>(), 32);
        }
        let name = to_wide(&mutex_name_for_home(home));
        unsafe {
            let h1 = CreateMutexW(null_mut(), 1, name.as_ptr());
            assert!(!h1.is_null(), "first CreateMutexW failed");
            assert_ne!(GetLastError(), ERROR_ALREADY_EXISTS);

            let h2 = CreateMutexW(null_mut(), 1, name.as_ptr());
            assert!(!h2.is_null(), "second CreateMutexW failed");
            assert_eq!(GetLastError(), ERROR_ALREADY_EXISTS);

            CloseHandle(h2);
            CloseHandle(h1);
        }
        let test_name = format!("{}-tray-slot", mutex_name_for_home(home));
        let slot = claim_tray_slot(&test_name).unwrap().unwrap();
        assert!(claim_tray_slot(&test_name).unwrap().is_none());
        drop(slot);
        assert!(claim_tray_slot(&test_name).unwrap().is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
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
                "eva-tray-test-{tag}-{}-{nanos}",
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

    #[test]
    fn parses_tray_cli_flags_and_equals_form() {
        let parsed = parse_tray_args(["--home", "/tmp/demo-eva", "--no-open"]).unwrap();
        assert_eq!(parsed.home, Some(PathBuf::from("/tmp/demo-eva")));
        assert!(parsed.no_open);
        assert!(!parsed.show_help);

        let eq = parse_tray_args(["--home=/tmp/demo-two"]).unwrap();
        assert_eq!(eq.home, Some(PathBuf::from("/tmp/demo-two")));
        assert!(!eq.no_open);

        assert!(parse_tray_args(["--home"]).is_err());
        assert!(parse_tray_args(["--home", "--help"]).is_err());
        assert!(parse_tray_args(["--home", "--no-open"]).is_err());
        assert!(parse_tray_args(["--home=one", "--home", "two"]).is_err());
        assert!(parse_tray_args(["--unknown"]).is_err());
        assert_eq!(
            parse_tray_args(["--stop-in", r"C:\Eva\"]).unwrap().stop_in,
            Some(PathBuf::from(r"C:\Eva"))
        );
    }

    #[test]
    fn a_link_from_outside_opens_a_page_of_eva_and_nothing_else() {
        let parsed = parse_tray_args(["--home", "/tmp/demo", "--page", "eva:#/routines?routine=r-1"]).unwrap();
        assert_eq!(parsed.page.as_deref(), Some("#/routines?routine=r-1"));
        for link in ["", "#/work", "eva:", "eva:#pair=abc", "eva:https://example.com/#/", "https://example.com", "eva:#/a b", "eva:#/\" --no-open"] {
            assert!(parse_tray_args(["--page", link]).is_err(), "{link:?}");
        }
        for more in [["--home", "/tmp/other"], ["--stop-in", "/tmp/other"]] {
            assert!(parse_tray_args(["--page", "eva:#/work", more[0], more[1]]).is_err());
        }
    }

    #[test]
    fn the_first_window_keeps_the_page_from_the_notification() {
        let home = Path::new("demo folder");
        let parsed = parse_tray_args(["--page", "eva:#/routines?routine=r-1&tab=work"]).unwrap();
        assert_eq!(
            first_window_args(home, parsed.page.as_deref()),
            ["open", "--app", "--home", "demo folder", "--page", "#/routines?routine=r-1&tab=work"]
        );
        assert_eq!(first_window_args(home, None), ["open", "--app", "--home", "demo folder"]);
    }

    #[test]
    fn resolves_configured_bind_and_section_urls() {
        let dir = TempDir::new("bind");
        assert_eq!(current_address(&dir.0).display_addr, "127.0.0.1:4310");

        fs::write(
            dir.0.join(CONFIG_FILE_NAME),
            "[server]\nbind = \"0.0.0.0:4399\"\n",
        )
        .unwrap();
        let addr = current_address(&dir.0);
        assert_eq!(addr.connect_host, "127.0.0.1");
        assert_eq!(addr.port, 4399);
        assert_eq!(addr.app_url(None), "http://127.0.0.1:4399/app/");
        assert_eq!(
            addr.app_url(Some("#/models")),
            "http://127.0.0.1:4399/app/#/models"
        );
        assert_eq!(
            addr.app_url(Some("#/work")),
            "http://127.0.0.1:4399/app/#/work"
        );

        // A lost settings file leaves Eva at the address of her last working settings.
        fs::write(dir.0.join(eva_doctor::LAST_GOOD_SETTINGS_FILE), "[server]\nbind = \"127.0.0.1:4398\"\n").unwrap();
        for lost in ["", "[server\n"] {
            fs::write(dir.0.join(CONFIG_FILE_NAME), lost).unwrap();
            assert_eq!(current_address(&dir.0).port, 4398, "{lost:?}");
        }
        // Only `eva-d` sees a wrong type in another section.
        fs::write(dir.0.join(CONFIG_FILE_NAME), "[server]\nbind = \"127.0.0.1:4999\"\n[chat]\napproval_wait_secs = \"soon\"\n").unwrap();
        assert_eq!(read_configured_bind(&dir.0, |_| SettingsCheck::Refused("wrong type".into())), "127.0.0.1:4398");
        assert_eq!(read_configured_bind(&dir.0, |_| SettingsCheck::Usable), "127.0.0.1:4999");

        let ipv6 = resolve_app_address("[::]:5100").unwrap();
        assert_eq!(ipv6.connect_host, "::1");
        assert_eq!(ipv6.display_addr, "[::1]:5100");
        assert_eq!(ipv6.app_url(None), "http://[::1]:5100/app/");
    }

    #[test]
    fn mutex_name_and_hash_split_are_stable_and_case_normalized() {
        let a = Path::new(r"C:\Users\Demo\.eva-runtime\");
        let b = Path::new(r"c:/users/demo/.eva-runtime");
        assert_eq!(mutex_name_for_home(a), mutex_name_for_home(b));
        assert!(mutex_name_for_home(a).starts_with("Local\\EvaTray_"));
        assert_eq!(window_title_for_home(a), window_title_for_home(b));

        let other = Path::new(r"C:\Users\Other\.eva-runtime");
        assert_ne!(mutex_name_for_home(a), mutex_name_for_home(other));

        let hash = 0x1234_5678_9abc_def0u64;
        assert_eq!(split_hash_wparam_lparam(hash), (0x9abc_def0, 0x1234_5678));
    }

    #[test]
    fn renders_crisp_32x32_rgba_eva_icon() {
        let pixels = render_eva_icon_bgra();
        assert_eq!(pixels.len(), ICON_SIZE * ICON_SIZE * 4);

        // Extreme outer corner (0, 0) must be fully transparent (rounded tile).
        assert_eq!(pixels[3], 0, "corner pixel should be transparent");

        // Must contain dark tile pixels (#141b1e -> B=0x1e, G=0x1b, R=0x14) and teal pixels.
        let mut dark_count = 0usize;
        let mut teal_count = 0usize;
        for px in pixels.chunks_exact(4) {
            let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
            if a == 255 && r == 0x14 && g == 0x1b && b == 0x1e {
                dark_count += 1;
            }
            if a == 255 && g > 0xb0 && b > 0xa0 && r < 0x90 {
                teal_count += 1;
            }
        }
        assert!(dark_count > 100, "expected dark tile pixels, got {dark_count}");
        assert!(teal_count > 60, "expected teal glyph/spark pixels, got {teal_count}");
    }

    #[test]
    fn status_labels_and_tooltips_match_states() {
        assert_eq!(format_status_label(DaemonState::Restarting, ""), "Status: Restarting...");
        assert_eq!(format_tooltip(DaemonState::Stopped, "localhost"), "Eva - Stopped (localhost)");
        assert_eq!(
            format_status_label(DaemonState::Running, "127.0.0.1:4310"),
            "Status: Running (127.0.0.1:4310)"
        );
        assert_eq!(
            format_status_label(DaemonState::Starting, "127.0.0.1:4310"),
            "Status: Starting..."
        );
        assert_eq!(
            format_tooltip(DaemonState::Running, "127.0.0.1:4310"),
            "Eva - Running (127.0.0.1:4310)"
        );
    }

    #[test]
    fn health_probe_reads_loopback_api_health_and_data_dir() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut req = [0u8; 512];
                let _ = sock.read(&mut req);
                let req_str = String::from_utf8_lossy(&req);
                assert!(
                    req_str.starts_with("GET /api/health HTTP/1.1"),
                    "unexpected request: {req_str}"
                );
                let body = r#"{"status":"ok","data_dir":"/tmp/demo-home"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        let result = probe_daemon_health("127.0.0.1", port, Duration::from_secs(2));
        handle.join().unwrap();
        assert_eq!(
            result,
            HealthProbe::Healthy {
                data_dir: Some("/tmp/demo-home".to_string())
            }
        );
    }

    #[test]
    fn parses_netstat_listening_pids_for_exact_port() {
        let sample = "\
  Proto  Local Address          Foreign Address        State           PID
  TCP    127.0.0.1:4310         0.0.0.0:0              LISTENING       4242
  TCP    127.0.0.1:43100        0.0.0.0:0              LISTENING       9999
  TCP    127.0.0.1:4310         127.0.0.1:55123        ESTABLISHED     4242
  TCP    [::1]:4310             [::]:0                 LISTENING       5151
";
        assert_eq!(parse_netstat_listening_pids(sample, 4310), vec![4242, 5151]);
        assert!(parse_netstat_listening_pids(sample, 4311).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn windows_create_eva_icon_indirect_succeeds() {
        let icon = win_tray::create_eva_icon().expect("CreateIconIndirect should return HICON");
        assert!(!icon.is_null());
        win_tray::destroy_icon(icon);
    }

    #[cfg(windows)]
    #[test]
    fn windows_abi_struct_sizes_and_single_instance_mutex() {
        let dir = TempDir::new("mutex");
        win_tray::check_abi_sizes_and_single_instance_mutex(&dir.0);
    }
}

//! Connecting a phone to Eva: the one-time code, the addresses a phone can use to reach this
//! computer, the pairing link the phone scans, and that link drawn as a QR code.
//!
//! The pairing link has a fixed shape that the phone app reads:
//!
//! ```text
//! eva://pair?v=1&name=<server name>&u=<base URL>[&u=<base URL>…]&code=<one-time code>
//! ```
//!
//! Every value is percent-encoded. There are at most [`MAX_URLS`] `u` values, ordered the way
//! the phone should try them: same-network addresses first, then VPN addresses (100.64.0.0/10 or
//! `*.ts.net`), then public https addresses.
//!
//! The link carries a one-time code, never the sign-in token. The daemon hands the token over
//! only to a phone that sends the code back while it is still waiting (`POST /api/pair/claim`).
//!
//! A browser on another computer connects with the same kind of code. Its link is an ordinary
//! address of Eva's web interface with the code after the `#` ([`browser_link`]).
#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, UdpSocket};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[cfg(any(target_os = "linux", test))]
mod linux_lan;

/// How long a code works.
pub const CODE_TTL: Duration = Duration::from_secs(600);
/// Most addresses one link carries.
pub const MAX_URLS: usize = 8;
/// Saved extra addresses, inside the Eva data folder.
pub const ADDRESSES_FILE: &str = "phone-addresses.json";
/// Longest server name shown on the phone.
pub const MAX_NAME_CHARS: usize = 40;
/// Name used when nothing better is known.
pub const DEFAULT_NAME: &str = "Eva";
/// Modules of light border drawn around the QR code.
pub const QUIET_ZONE: usize = 4;
/// Test override for the home-network address of this computer.
pub const TEST_LAN_IP_ENV: &str = "EVA_TEST_LAN_IP";
/// Test override for the VPN address of this computer.
pub const TEST_VPN_IP_ENV: &str = "EVA_TEST_VPN_IP";

// ---------------------------------------------------------------------------------------------
// One-time code
// ---------------------------------------------------------------------------------------------

/// A new one-time code: 128 bits from the operating system's random source, as 32 lowercase hex
/// characters.
pub fn new_code() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|e| format!("The computer's random source did not answer: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

// ---------------------------------------------------------------------------------------------
// Addresses
// ---------------------------------------------------------------------------------------------

/// Where an address leads, which also decides the order the phone tries them in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressKind {
    /// The home or office network (private, loopback or link-local addresses, `.local` names).
    SameNetwork,
    /// A VPN such as Tailscale (100.64.0.0/10, `*.ts.net`).
    Vpn,
    /// A public address, reached over https.
    Internet,
}

impl AddressKind {
    /// Short label for people.
    pub fn label(self) -> &'static str {
        match self {
            AddressKind::SameNetwork => "Same network",
            AddressKind::Vpn => "VPN",
            AddressKind::Internet => "Internet",
        }
    }

    /// The value used in JSON.
    pub fn id(self) -> &'static str {
        match self {
            AddressKind::SameNetwork => "same_network",
            AddressKind::Vpn => "vpn",
            AddressKind::Internet => "internet",
        }
    }
}

fn is_cgnat(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 100 && (o[1] & 0xc0) == 64
}

fn ipv4_kind(ip: Ipv4Addr) -> AddressKind {
    if is_cgnat(ip) {
        AddressKind::Vpn
    } else if ip.is_private() || ip.is_loopback() || ip.is_link_local() {
        AddressKind::SameNetwork
    } else {
        AddressKind::Internet
    }
}

fn ipv6_kind(ip: Ipv6Addr) -> AddressKind {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return ipv4_kind(v4);
    }
    let s = ip.segments();
    // Tailscale's own IPv6 range (fd7a:115c:a1e0::/48).
    if s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0 {
        return AddressKind::Vpn;
    }
    if ip.is_loopback() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 {
        AddressKind::SameNetwork
    } else {
        AddressKind::Internet
    }
}

/// What kind of address a host (an IP address or a name, IPv6 with or without brackets) is.
pub fn host_kind(host: &str) -> AddressKind {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(v4) = bare.parse::<Ipv4Addr>() {
        return ipv4_kind(v4);
    }
    if let Ok(v6) = bare.parse::<Ipv6Addr>() {
        return ipv6_kind(v6);
    }
    let name = bare.trim_end_matches('.').to_ascii_lowercase();
    if name.ends_with(".ts.net") {
        AddressKind::Vpn
    } else if name == "localhost" || name.ends_with(".local") || !name.contains('.') {
        AddressKind::SameNetwork
    } else {
        AddressKind::Internet
    }
}

/// The host part of a base URL as [`validate_url`] writes it (`scheme://host[:port]`).
fn url_host(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    if let Some(end) = rest.strip_prefix('[').and_then(|r| r.find(']')) {
        return &rest[..end + 2];
    }
    rest.rsplit_once(':').map(|(h, _)| h).unwrap_or(rest)
}

/// What kind of address a base URL leads to.
pub fn classify_url(url: &str) -> AddressKind {
    host_kind(url_host(url))
}

/// Whether a web address leads to this computer itself (`127.0.0.0/8`, `::1` or `localhost`).
pub fn is_loopback_url(url: &str) -> bool {
    let authority = url
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(url)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let bare = url_host(authority)
        .trim_start_matches('[')
        .trim_end_matches(']');
    if let Ok(v4) = bare.parse::<Ipv4Addr>() {
        return v4.is_loopback();
    }
    if let Ok(v6) = bare.parse::<Ipv6Addr>() {
        return v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback());
    }
    bare.trim_end_matches('.').eq_ignore_ascii_case("localhost")
}

/// Check an address someone typed and write it the one way the link uses:
/// `http(s)://host[:port]`, lowercase, without a trailing slash.
///
/// Plain `http://` is accepted only for addresses on the home network, a VPN, `.local` names,
/// names without a dot and this computer itself; anything else must use https.
pub fn validate_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("The address is empty.".into());
    }
    let Some((scheme, rest)) = raw.split_once("://") else {
        return Err(format!(
            "\"{raw}\" is not a web address. Start it with https:// (or http:// on a home network or VPN)."
        ));
    };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!(
            "\"{raw}\" must start with https:// (or http:// on a home network or VPN)."
        ));
    }
    if rest.contains('?') || rest.contains('#') {
        return Err(format!(
            "Leave out the part after ? or # in \"{raw}\"; the phone needs only the address."
        ));
    }
    let rest = rest.trim_end_matches('/');
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if !path.is_empty() {
        return Err(format!(
            "Use the address without a path, like https://eva.example.com (not \"{raw}\")."
        ));
    }
    if authority.contains('@') {
        return Err("Leave the user name and password out of the address.".into());
    }
    if authority.is_empty() {
        return Err(format!("\"{raw}\" has no host name."));
    }
    let (host, port) = split_host_port(authority)
        .ok_or_else(|| format!("\"{raw}\" does not have a usable host name or port."))?;
    let kind = host_kind(&host);
    if scheme == "http" && kind == AddressKind::Internet {
        return Err(format!(
            "Use https:// for {host}: plain http:// is only accepted for addresses on your home network or a VPN."
        ));
    }
    Ok(match port {
        Some(p) => format!("{scheme}://{host}:{p}"),
        None => format!("{scheme}://{host}"),
    })
}

/// `host[:port]` or `[v6][:port]` → (host as written in a URL, port).
fn split_host_port(authority: &str) -> Option<(String, Option<u16>)> {
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let end = inner.find(']')?;
        let v6: Ipv6Addr = inner[..end].parse().ok()?;
        let after = &inner[end + 1..];
        let port = match after {
            "" => None,
            p => Some(p.strip_prefix(':')?),
        };
        (format!("[{v6}]"), port)
    } else {
        let (h, p) = match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        };
        if h.is_empty() || h.contains(':') {
            return None;
        }
        let ok = h
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
            && !h.starts_with('.')
            && !h.starts_with('-')
            && !h.contains("..");
        if !ok {
            return None;
        }
        (h.trim_end_matches('.').to_ascii_lowercase(), p)
    };
    let port = match port {
        None => None,
        Some(p) => {
            let n: u16 = p.parse().ok()?;
            if n == 0 {
                return None;
            }
            Some(n)
        }
    };
    if host.is_empty() {
        return None;
    }
    Some((host, port))
}

/// Drop repeats (keeping the first), order same network → VPN → internet (keeping the given
/// order within each kind) and keep at most [`MAX_URLS`].
pub fn order_urls(urls: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for u in urls {
        if !seen.contains(&u) {
            seen.push(u);
        }
    }
    seen.sort_by_key(|u| classify_url(u));
    seen.truncate(MAX_URLS);
    seen
}

/// `http://<ip>:<port>`, with brackets for IPv6.
pub fn base_url_for(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v4) => format!("http://{v4}:{port}"),
        IpAddr::V6(v6) => format!("http://[{v6}]:{port}"),
    }
}

// ---------------------------------------------------------------------------------------------
// This computer's addresses
// ---------------------------------------------------------------------------------------------

/// The address the operating system would send from to reach `target` (no packet is sent: a
/// UDP socket only picks a route when it is connected).
fn source_ipv4_toward(target: &str) -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect(target).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

fn test_override(var: &str) -> Option<String> {
    env::var(var)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// This computer's IPv4 address on the home network, if it has one.
///
/// `EVA_TEST_LAN_IP` overrides the answer (tests and demos).
pub fn detect_lan_ipv4() -> Result<Option<String>, String> {
    if let Some(raw) = test_override(TEST_LAN_IP_ENV) {
        let ip: Ipv4Addr = raw
            .parse()
            .map_err(|_| format!("{TEST_LAN_IP_ENV} '{raw}' is not a valid IPv4 address."))?;
        if ip.is_loopback() || ip.is_unspecified() {
            return Err(format!(
                "{TEST_LAN_IP_ENV} '{raw}' must be a non-loopback LAN IPv4 address."
            ));
        }
        return Ok(Some(ip.to_string()));
    }
    // 192.0.2.1 is a documentation address: the route toward it is the default route.
    let source = source_ipv4_toward("192.0.2.1:80");
    #[cfg(target_os = "linux")]
    let source = linux_lan::resolve(source, linux_lan::detect);
    Ok(source.filter(|ip| !is_cgnat(*ip)).map(|ip| ip.to_string()))
}

/// This computer's VPN address (100.64.0.0/10, the range Tailscale uses), if it has one.
///
/// `EVA_TEST_VPN_IP` overrides the answer (tests and demos).
pub fn detect_vpn_ipv4() -> Result<Option<String>, String> {
    if let Some(raw) = test_override(TEST_VPN_IP_ENV) {
        let ip: Ipv4Addr = raw
            .parse()
            .map_err(|_| format!("{TEST_VPN_IP_ENV} '{raw}' is not a valid IPv4 address."))?;
        if !is_cgnat(ip) {
            return Err(format!(
                "{TEST_VPN_IP_ENV} '{raw}' must be in 100.64.0.0/10."
            ));
        }
        return Ok(Some(ip.to_string()));
    }
    // 100.100.100.100 is the VPN's own resolver address: only a VPN routes toward it.
    Ok(source_ipv4_toward("100.100.100.100:53")
        .filter(|ip| is_cgnat(*ip))
        .map(|ip| ip.to_string()))
}

/// What Eva's `[server].bind` setting means for a phone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listening {
    pub bind: String,
    pub port: u16,
    /// Only this computer can connect (127.0.0.1, ::1 or localhost).
    pub loopback_only: bool,
    /// Listens on every address of the computer (0.0.0.0 or ::).
    pub all_addresses: bool,
    /// The one non-loopback address Eva listens on, when it names one.
    pub specific: Option<IpAddr>,
}

/// Read a bind setting such as `127.0.0.1:4310`, `0.0.0.0:4310` or `[::]:4310`.
pub fn listening(bind: &str) -> Listening {
    let bind = bind.trim();
    let mut out = Listening {
        bind: bind.to_string(),
        port: 4310,
        loopback_only: true,
        all_addresses: false,
        specific: None,
    };
    if let Ok(sa) = bind.parse::<std::net::SocketAddr>() {
        out.port = sa.port();
        let ip = sa.ip();
        if ip.is_unspecified() {
            out.loopback_only = false;
            out.all_addresses = true;
        } else if !ip.is_loopback() {
            out.loopback_only = false;
            out.specific = Some(ip);
        }
    } else if let Some((_, p)) = bind.rsplit_once(':') {
        // `localhost:4310` and other names: treated as this computer only.
        if let Ok(p) = p.parse() {
            out.port = p;
        }
    }
    out
}

/// The addresses a phone can use, found from the bind setting: none when Eva listens only on
/// this computer; the named address when it listens on one; the home-network and VPN addresses
/// when it listens on all of them.
pub fn detected_urls(listen: &Listening) -> Vec<String> {
    if listen.loopback_only {
        return Vec::new();
    }
    if let Some(ip) = listen.specific {
        return vec![base_url_for(ip, listen.port)];
    }
    let mut urls = Vec::new();
    if let Ok(Some(ip)) = detect_lan_ipv4() {
        urls.push(format!("http://{ip}:{}", listen.port));
    }
    if let Ok(Some(ip)) = detect_vpn_ipv4() {
        urls.push(format!("http://{ip}:{}", listen.port));
    }
    urls
}

// ---------------------------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------------------------

/// Trim, drop control characters and keep at most `max` characters.
pub fn clean_text(raw: &str, max: usize) -> String {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    cleaned
        .trim()
        .chars()
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// A host name without its domain (`studio.example.com` → `studio`), cleaned and capped.
pub fn clean_host_name(raw: &str) -> Option<String> {
    let first = raw.trim().split('.').next().unwrap_or("");
    let name = clean_text(first, MAX_NAME_CHARS);
    (!name.is_empty()).then_some(name)
}

/// This computer's name: `HOSTNAME` / `COMPUTERNAME`, else the `hostname` command.
pub fn host_name() -> Option<String> {
    for var in ["HOSTNAME", "COMPUTERNAME"] {
        if let Some(n) = env::var(var).ok().as_deref().and_then(clean_host_name) {
            return Some(n);
        }
    }
    let mut cmd = Command::new("hostname");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    clean_host_name(&String::from_utf8_lossy(&out.stdout))
}

// ---------------------------------------------------------------------------------------------
// Link
// ---------------------------------------------------------------------------------------------

/// Percent-encode everything except the unreserved characters `A-Z a-z 0-9 - . _ ~`.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Undo [`percent_encode`]; `None` for a broken escape or text that is not UTF-8.
pub fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The pairing link the phone scans.
pub fn build_link(name: &str, urls: &[String], code: &str) -> String {
    let mut link = format!("eva://pair?v=1&name={}", percent_encode(name));
    for u in urls.iter().take(MAX_URLS) {
        link.push_str("&u=");
        link.push_str(&percent_encode(u));
    }
    link.push_str("&code=");
    link.push_str(&percent_encode(code));
    link
}

/// The link a browser on another computer opens to connect with a one-time code:
/// `<base>/app/#pair=<code>`.
///
/// The code sits after the `#`, the part of an address a browser keeps to itself and never
/// sends to a server, so it does not end up in a request line or a proxy's log.
pub fn browser_link(base_url: &str, code: &str) -> String {
    format!("{}/app/#pair={code}", base_url.trim_end_matches('/'))
}

/// Like [`browser_link`], and carries an Eva page (`#/...`) to open once signed in or when the
/// browser already is.
pub fn browser_link_to(base_url: &str, code: &str, page: &str) -> String {
    let link = browser_link(base_url, code);
    if page.starts_with("#/") {
        format!("{link}&go={}", percent_encode(page))
    } else {
        link
    }
}

/// A pairing link read back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairLink {
    pub version: String,
    pub name: String,
    pub urls: Vec<String>,
    pub code: String,
}

/// Read a pairing link (used by tests and by anything that wants to check one).
pub fn parse_link(link: &str) -> Option<PairLink> {
    let query = link.strip_prefix("eva://pair?")?;
    let mut out = PairLink {
        version: String::new(),
        name: String::new(),
        urls: Vec::new(),
        code: String::new(),
    };
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        let v = percent_decode(v)?;
        match k {
            "v" => out.version = v,
            "name" => out.name = v,
            "u" => out.urls.push(v),
            "code" => out.code = v,
            _ => {}
        }
    }
    (!out.code.is_empty()).then_some(out)
}

// ---------------------------------------------------------------------------------------------
// QR code
// ---------------------------------------------------------------------------------------------

/// The QR code of some text as a grid of dark and light modules (without the quiet zone).
#[derive(Clone, Debug)]
pub struct QrMatrix {
    width: usize,
    dark: Vec<bool>,
}

impl QrMatrix {
    pub fn new(text: &str) -> Option<Self> {
        let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::L)
            .ok()?;
        let width = code.width();
        let dark = code
            .to_colors()
            .into_iter()
            .map(|c| c == qrcode::Color::Dark)
            .collect();
        Some(Self { width, dark })
    }

    /// Modules per side, without the quiet zone.
    pub fn width(&self) -> usize {
        self.width
    }

    /// Whether a module is dark; anything outside the grid is light.
    pub fn is_dark(&self, x: isize, y: isize) -> bool {
        if x < 0 || y < 0 {
            return false;
        }
        let (x, y) = (x as usize, y as usize);
        x < self.width && y < self.width && self.dark[y * self.width + x]
    }
}

/// The QR code as SVG: dark modules on white, quiet zone included.
pub fn qr_svg(text: &str) -> Option<String> {
    let code =
        qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::L).ok()?;
    Some(
        code.render::<qrcode::render::svg::Color>()
            .dark_color(qrcode::render::svg::Color("#000000"))
            .light_color(qrcode::render::svg::Color("#ffffff"))
            .quiet_zone(true)
            .min_dimensions(264, 264)
            .build(),
    )
}

/// The QR code for a terminal: two modules per character row with Unicode half blocks, quiet
/// zone included. With `color` every row sets black on white itself, so the code reads the same
/// on light and dark terminal themes; without it the text has no escape codes at all.
pub fn qr_terminal(text: &str, color: bool) -> Option<String> {
    let m = QrMatrix::new(text)?;
    let q = QUIET_ZONE as isize;
    let size = m.width() as isize;
    let mut out = String::new();
    let mut y = -q;
    while y < size + q {
        if color {
            out.push_str("\x1b[30;47m");
        }
        for x in -q..size + q {
            let top = m.is_dark(x, y);
            let bottom = m.is_dark(x, y + 1);
            out.push(match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        if color {
            out.push_str("\x1b[0m");
        }
        out.push('\n');
        y += 2;
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// Saved addresses
// ---------------------------------------------------------------------------------------------

#[derive(Default, Serialize, Deserialize)]
struct SavedFile {
    #[serde(default)]
    urls: Vec<String>,
}

/// Saved extra addresses from `<home>/phone-addresses.json`. A missing or broken file means
/// none; entries that are no longer valid are skipped.
pub fn load_saved_urls(home: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(home.join(ADDRESSES_FILE)) else {
        return Vec::new();
    };
    let parsed: SavedFile = serde_json::from_str(&text).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for u in parsed.urls {
        if let Ok(v) = validate_url(&u) {
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out.truncate(MAX_URLS);
    out
}

fn write_saved(home: &Path, urls: &[String]) -> Result<(), String> {
    fs::create_dir_all(home).map_err(|e| format!("Could not create {}: {e}", home.display()))?;
    let path = home.join(ADDRESSES_FILE);
    let tmp = home.join(format!("{ADDRESSES_FILE}.tmp"));
    let body = serde_json::to_string_pretty(&SavedFile {
        urls: urls.to_vec(),
    })
    .map_err(|e| e.to_string())?;
    fs::write(&tmp, format!("{body}\n"))
        .map_err(|e| format!("Could not write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

/// Add already-validated addresses to the saved ones (newest last, at most [`MAX_URLS`], the
/// oldest dropped first). Returns the saved list.
pub fn remember_urls(home: &Path, new: &[String]) -> Result<Vec<String>, String> {
    let mut urls = load_saved_urls(home);
    if new.iter().all(|u| urls.contains(u)) {
        return Ok(urls);
    }
    for u in new {
        urls.retain(|x| x != u);
        urls.push(u.clone());
    }
    while urls.len() > MAX_URLS {
        urls.remove(0);
    }
    write_saved(home, &urls)?;
    Ok(urls)
}

/// Forget one saved address (compared in the form [`validate_url`] writes). Returns whether it
/// was there and the saved list after.
pub fn forget_url(home: &Path, url: &str) -> Result<(bool, Vec<String>), String> {
    let wanted = validate_url(url).unwrap_or_else(|_| url.trim().trim_end_matches('/').to_string());
    let mut urls = load_saved_urls(home);
    let before = urls.len();
    urls.retain(|u| u != &wanted);
    if urls.len() == before {
        return Ok((false, urls));
    }
    write_saved(home, &urls)?;
    Ok((true, urls))
}

// ---------------------------------------------------------------------------------------------
// Plain notes
// ---------------------------------------------------------------------------------------------

/// Note shown when Eva listens only on this computer.
pub fn loopback_note(bind: &str) -> String {
    format!(
        "Eva only listens on this computer ({bind}), so a phone cannot reach it over Wi-Fi. To allow the home network, run `eva serve lan --apply`, then restart Eva (`eva service restart`)."
    )
}

/// Note shown when a plain http address on the home network is offered.
pub const HTTP_NOTE: &str =
    "Plain http:// on the home network is not encrypted. Use it only on a network you trust.";

/// The three ways to make this computer reachable, shown when no address is usable.
pub fn no_address_notes() -> Vec<String> {
    vec![
        "A phone cannot reach this computer yet. There are three ways to fix that:".into(),
        "1. Same Wi-Fi: run `eva serve lan --apply`, then restart Eva (`eva service restart`) and run `eva phone` again.".into(),
        "2. Anywhere, through a VPN such as Tailscale on this computer and the phone: let Eva listen beyond this computer the same way (`eva serve lan --apply`, then restart Eva) and run `eva phone` again.".into(),
        "3. Anywhere, through a public https address from a tunnel or reverse proxy (see docs/hosting.md): run `eva phone --url https://eva.example.com`.".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) struct TempDir(pub(super) std::path::PathBuf);
    impl TempDir {
        pub(super) fn new(tag: &str) -> Self {
            let code = new_code().unwrap();
            let p = env::temp_dir().join(format!("eva-pair-{tag}-{code}"));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn codes_are_32_lowercase_hex_and_differ() {
        let a = new_code().unwrap();
        let b = new_code().unwrap();
        assert_eq!(a.len(), 32);
        assert!(
            a.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "{a}"
        );
        assert_ne!(a, b);
    }

    #[test]
    fn urls_are_checked_and_written_one_way() {
        assert_eq!(
            validate_url("https://Eva.Example.com/").unwrap(),
            "https://eva.example.com"
        );
        assert_eq!(
            validate_url(" http://192.168.1.20:4310// ").unwrap(),
            "http://192.168.1.20:4310"
        );
        assert_eq!(
            validate_url("http://studio.local:4310").unwrap(),
            "http://studio.local:4310"
        );
        assert_eq!(
            validate_url("http://studio:4310").unwrap(),
            "http://studio:4310"
        );
        assert_eq!(
            validate_url("http://studio.tail1234.ts.net").unwrap(),
            "http://studio.tail1234.ts.net"
        );
        assert_eq!(
            validate_url("http://100.101.102.103:4310").unwrap(),
            "http://100.101.102.103:4310"
        );
        assert_eq!(
            validate_url("http://127.0.0.1:4310").unwrap(),
            "http://127.0.0.1:4310"
        );
        assert_eq!(
            validate_url("http://[fd00::20]:4310").unwrap(),
            "http://[fd00::20]:4310"
        );
        assert_eq!(
            validate_url("HTTPS://eva.example.com:8443").unwrap(),
            "https://eva.example.com:8443"
        );

        for bad in [
            "",
            "eva.example.com",
            "ftp://eva.example.com",
            "http://eva.example.com",
            "http://203.0.113.5:4310",
            "https://eva.example.com/app",
            "https://eva.example.com/?a=1",
            "https://eva.example.com#x",
            "https://user:pw@eva.example.com",
            "https://",
            "https://eva.example.com:0",
            "https://eva.example.com:99999",
            "https://ev a.example.com",
            "https://[::1",
        ] {
            assert!(validate_url(bad).is_err(), "should be refused: {bad:?}");
        }
        let msg = validate_url("http://eva.example.com").unwrap_err();
        assert!(msg.contains("https://"), "{msg}");
    }

    #[test]
    fn addresses_are_classified_and_ordered() {
        assert_eq!(
            classify_url("http://192.168.1.20:4310"),
            AddressKind::SameNetwork
        );
        assert_eq!(
            classify_url("http://10.0.0.5:4310"),
            AddressKind::SameNetwork
        );
        assert_eq!(
            classify_url("http://studio.local:4310"),
            AddressKind::SameNetwork
        );
        assert_eq!(
            classify_url("http://[fe80::1]:4310"),
            AddressKind::SameNetwork
        );
        assert_eq!(
            classify_url("http://100.101.102.103:4310"),
            AddressKind::Vpn
        );
        assert_eq!(
            classify_url("https://studio.tail1234.ts.net"),
            AddressKind::Vpn
        );
        assert_eq!(
            classify_url("http://[fd7a:115c:a1e0::1]:4310"),
            AddressKind::Vpn
        );
        assert_eq!(
            classify_url("https://eva.example.com"),
            AddressKind::Internet
        );
        assert_eq!(
            classify_url("https://eva.example.com:8443"),
            AddressKind::Internet
        );

        let ordered = order_urls(vec![
            "https://eva.example.com".to_string(),
            "http://100.101.102.103:4310".to_string(),
            "http://192.168.1.20:4310".to_string(),
            "https://eva.example.com".to_string(),
        ]);
        assert_eq!(
            ordered,
            vec![
                "http://192.168.1.20:4310",
                "http://100.101.102.103:4310",
                "https://eva.example.com"
            ]
        );
        let many: Vec<String> = (1..=12)
            .map(|i| format!("https://e{i}.example.com"))
            .collect();
        assert_eq!(order_urls(many).len(), MAX_URLS);
    }

    #[test]
    fn bind_settings_are_read() {
        let l = listening("127.0.0.1:4310");
        assert!(l.loopback_only && !l.all_addresses && l.port == 4310);
        assert!(detected_urls(&l).is_empty());
        assert!(listening("localhost:4311").loopback_only);
        assert!(listening("[::1]:4310").loopback_only);
        let l = listening("0.0.0.0:4312");
        assert!(!l.loopback_only && l.all_addresses && l.port == 4312);
        assert!(listening("[::]:4310").all_addresses);
        let l = listening("192.168.1.20:4310");
        assert_eq!(l.specific, Some("192.168.1.20".parse().unwrap()));
        assert_eq!(detected_urls(&l), vec!["http://192.168.1.20:4310"]);
        assert_eq!(
            detected_urls(&listening("[fd00::20]:4310")),
            vec!["http://[fd00::20]:4310"]
        );
    }

    #[test]
    fn link_round_trips_through_percent_encoding() {
        let urls = vec![
            "http://192.168.1.20:4310".to_string(),
            "https://eva.example.com".to_string(),
        ];
        let link = build_link("Studio & Co / ü", &urls, "00ff");
        assert!(link.starts_with("eva://pair?v=1&name=Studio%20%26%20Co%20%2F%20%C3%BC&u=http%3A%2F%2F192.168.1.20%3A4310&u="), "{link}");
        assert!(link.ends_with("&code=00ff"), "{link}");
        let back = parse_link(&link).unwrap();
        assert_eq!(back.version, "1");
        assert_eq!(back.name, "Studio & Co / ü");
        assert_eq!(back.urls, urls);
        assert_eq!(back.code, "00ff");
        assert_eq!(percent_decode("%zz"), None);
        let many: Vec<String> = (1..=12)
            .map(|i| format!("https://e{i}.example.com"))
            .collect();
        assert_eq!(
            parse_link(&build_link("x", &many, "c")).unwrap().urls.len(),
            MAX_URLS
        );
    }

    #[test]
    fn browser_link_points_at_the_app_and_keeps_the_code_after_the_hash() {
        let code = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            browser_link("http://192.168.1.20:4310", code),
            format!("http://192.168.1.20:4310/app/#pair={code}")
        );
        // A trailing slash on the address does not double up.
        assert_eq!(
            browser_link("https://eva.example.com/", code),
            format!("https://eva.example.com/app/#pair={code}")
        );
        assert_eq!(
            browser_link("http://[fd00::20]:4310", code),
            format!("http://[fd00::20]:4310/app/#pair={code}")
        );
        // The code comes after the `#`, never in the path or the query.
        let link = browser_link("https://eva.example.com", code);
        let (before, after) = link.split_once('#').unwrap();
        assert_eq!(before, "https://eva.example.com/app/");
        assert_eq!(after, format!("pair={code}"));
        assert!(!before.contains(code) && !before.contains('?'));
        // The address kind is still read from the link's host.
        assert_eq!(
            classify_url("http://192.168.1.20:4310"),
            AddressKind::SameNetwork
        );
        // The phone's link is a different thing and is not changed by this one.
        assert!(
            build_link("studio", &["https://eva.example.com".to_string()], code)
                .starts_with("eva://pair?v=1&name=studio&u=")
        );
    }

    #[test]
    fn browser_link_to_carries_the_page_after_the_code() {
        let code = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            browser_link_to("http://127.0.0.1:4310", code, ""),
            format!("http://127.0.0.1:4310/app/#pair={code}")
        );
        assert_eq!(
            browser_link_to("http://127.0.0.1:4310", code, "#/routines?routine=r-1"),
            format!("http://127.0.0.1:4310/app/#pair={code}&go=%23%2Froutines%3Froutine%3Dr-1")
        );
        assert_eq!(
            browser_link_to("http://127.0.0.1:4310", code, "#/work/s/a%20b"),
            format!("http://127.0.0.1:4310/app/#pair={code}&go=%23%2Fwork%2Fs%2Fa%2520b")
        );
        assert_eq!(
            browser_link_to("http://127.0.0.1:4310", code, "https://example.com"),
            format!("http://127.0.0.1:4310/app/#pair={code}")
        );
    }

    #[test]
    fn loopback_urls_are_recognized() {
        for local in [
            "http://127.0.0.1:4310",
            "http://127.0.0.1:4310/app/",
            "http://127.0.0.2:4310",
            "http://[::1]:4310",
            "http://[::1]:4310/app/",
            "http://[::ffff:127.0.0.1]:4310",
            "http://localhost:4310/app/",
            "http://LOCALHOST.:4310",
        ] {
            assert!(is_loopback_url(local), "expected loopback: {local}");
        }
        for remote in [
            "",
            "http://192.168.1.20:4310",
            "http://100.64.0.10:4310",
            "https://eva.example.com",
            "http://localhost.example.com:4310",
            "http://studio.local:4310",
        ] {
            assert!(!is_loopback_url(remote), "expected non-loopback: {remote}");
        }
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(
            clean_host_name("studio.example.com\n").as_deref(),
            Some("studio")
        );
        assert_eq!(clean_host_name("  ").as_deref(), None);
        assert_eq!(
            clean_host_name(&"a".repeat(60)).unwrap().chars().count(),
            MAX_NAME_CHARS
        );
        assert_eq!(clean_text("  my\u{7}phone\n ", 64), "myphone");
        assert_eq!(clean_text("ééé", 2), "éé");
    }

    #[test]
    fn qr_svg_and_terminal_drawing() {
        let link = build_link(
            "studio",
            &["http://192.168.1.20:4310".to_string()],
            &new_code().unwrap(),
        );
        let svg = qr_svg(&link).unwrap();
        assert!(
            svg.contains("<svg") && svg.contains("#ffffff") && svg.contains("#000000"),
            "{svg}"
        );

        let plain = qr_terminal(&link, false).unwrap();
        assert!(!plain.contains('\x1b'));
        let m = QrMatrix::new(&link).unwrap();
        let rows: Vec<&str> = plain.lines().collect();
        let full = m.width() + 2 * QUIET_ZONE;
        assert_eq!(rows.len(), full.div_ceil(2));
        assert!(rows.iter().all(|r| r.chars().count() == full));
        // The quiet zone is light: the first row and the first columns are blank.
        assert!(rows[0].chars().all(|c| c == ' '));
        assert!(rows[3].starts_with("    "));

        let colored = qr_terminal(&link, true).unwrap();
        assert!(colored
            .lines()
            .all(|l| l.starts_with("\x1b[30;47m") && l.ends_with("\x1b[0m")));
    }

    #[test]
    fn saved_addresses_persist_and_are_forgotten() {
        let home = TempDir::new("saved");
        assert!(load_saved_urls(&home.0).is_empty());
        let saved = remember_urls(&home.0, &["https://eva.example.com".to_string()]).unwrap();
        assert_eq!(saved, vec!["https://eva.example.com"]);
        let saved = remember_urls(&home.0, &["http://studio.tail1234.ts.net".to_string()]).unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(load_saved_urls(&home.0), saved);
        let (removed, after) = forget_url(&home.0, "https://EVA.example.com/").unwrap();
        assert!(removed);
        assert_eq!(after, vec!["http://studio.tail1234.ts.net"]);
        let (removed, _) = forget_url(&home.0, "https://other.example.com").unwrap();
        assert!(!removed);
        fs::write(home.0.join(ADDRESSES_FILE), "not json").unwrap();
        assert!(load_saved_urls(&home.0).is_empty());
    }

    #[test]
    fn vpn_range_edges() {
        assert_eq!(host_kind("100.64.0.1"), AddressKind::Vpn);
        assert_eq!(host_kind("100.127.255.254"), AddressKind::Vpn);
        assert_eq!(host_kind("100.128.0.1"), AddressKind::Internet);
        assert_eq!(host_kind("100.63.255.255"), AddressKind::Internet);
    }
}

//! Sign-in in the browser for a hosted server that offers it, as the Model Context Protocol
//! describes it: OAuth 2.1 with PKCE, a client that registers itself, and an answer that comes
//! back to this computer.
//!
//! The person signs in on the page of the app. Eva never sees the password. The tokens stay in
//! the key store and go only to the server they were made for and to its own sign-in service.

use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use eva_mcp::sent;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::Url;

use super::page::{self, Card, State};
use crate::catalog::{FieldKind, FieldSpec};
use crate::Error;

/// The private field that holds a sign-in.
pub const SLOT: &str = "sign_in";
const MAX_ANSWER: u64 = 256 * 1024;
/// How long the page still answers after the end, for a reload and for a link that was pressed late.
const AFTERWARDS: Duration = Duration::from_secs(600);
/// Renew this long before the token ends.
const MARGIN: i64 = 60;

/// The field with that name, as every server with a sign-in has it.
pub(crate) fn field() -> FieldSpec {
    private_field(SLOT, "Sign-in", "Eva filled this in when you signed in with the browser. A key works here too.")
}

pub(crate) fn private_field(slot: &str, label: &str, help: &str) -> FieldSpec {
    FieldSpec {
        slot: slot.into(),
        label: label.into(),
        secret: true,
        required: true,
        kind: FieldKind::Text,
        help: help.into(),
        placeholder: String::new(),
        default: None,
    }
}

/// The header that carries the value of a private field.
pub(crate) fn header(slot: &str) -> (String, String) {
    ("Authorization".into(), format!("Bearer {{{slot}}}"))
}

/// Where and how a server lets people sign in.
pub struct Offer {
    server: Url,
    issuer: String,
    authorize: Url,
    token: Url,
    register: Url,
    scope: String,
}

/// A page that waits for the person.
pub struct Waiting {
    /// The page to open. It is checked to be a normal web address.
    pub open: String,
    offer: Offer,
    listener: TcpListener,
    redirect: String,
    client: Client,
    verifier: String,
    state: String,
    card: Card,
}

#[derive(Serialize, Deserialize)]
struct Client {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secret: Option<String>,
}

/// What the key store keeps. It never appears in a message.
#[derive(Serialize, Deserialize)]
pub(crate) struct SignIn {
    pub(crate) access: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh: Option<String>,
    /// Seconds since 1970. Without it the server decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<i64>,
    client: Client,
    token: String,
    resource: String,
}

/// Ask a server how to sign in. Contacts the server and its sign-in service, and changes nothing.
/// `None` when it offers no sign-in that Eva can use safely.
pub fn offered(address: &str) -> Option<Offer> {
    let server = safe(address, None)?;
    let challenge = challenge(&server);
    let named = parameter(&challenge, "resource_metadata").and_then(|page| safe(&page, Some(&server)));
    let about = named.into_iter().chain(well_known(&server, "oauth-protected-resource")).find_map(|page| get(&page));
    let issuer = match &about {
        Some(about) if !covers(about["resource"].as_str()?, &server) => return None,
        Some(about) => safe(about["authorization_servers"][0].as_str()?, Some(&server))?,
        // Servers from before that page existed are their own sign-in service.
        None => server.join("/").ok()?,
    };
    let pages = well_known(&issuer, "oauth-authorization-server").into_iter().chain(well_known(&issuer, "openid-configuration"));
    let service = pages.filter_map(|page| get(&page)).find(|s| s["issuer"].as_str().is_some_and(|i| same(i, issuer.as_str())))?;
    let words = |list: &Value| list.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>();
    if !words(&service["code_challenge_methods_supported"]).iter().any(|m| m == "S256") {
        return None;
    }
    let page = |name: &str| service[name].as_str().and_then(|a| safe(a, Some(&server)));
    let scope = parameter(&challenge, "scope").unwrap_or_else(|| about.map(|a| words(&a["scopes_supported"]).join(" ")).unwrap_or_default());
    Some(Offer {
        issuer: issuer.to_string(),
        authorize: page("authorization_endpoint")?,
        token: page("token_endpoint")?,
        register: page("registration_endpoint")?,
        scope,
        server,
    })
}

impl Offer {
    /// The site on which the person signs in.
    pub fn site(&self) -> &str {
        self.authorize.host_str().unwrap_or_default()
    }

    /// Prepare the page. The browser that opens it has to run on this computer. `app` is the name
    /// a person knows, and `back` Eva's own address on this computer.
    pub fn begin(self, app: &str, back: Option<String>) -> Result<Waiting, String> {
        let cannot = |_| "Eva could not wait for the answer of the browser. Try again.".to_string();
        // The answer comes to a port that only this computer reaches.
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(cannot)?;
        listener.set_nonblocking(true).map_err(cannot)?;
        let redirect = format!("http://127.0.0.1:{}/callback", listener.local_addr().map_err(cannot)?.port());
        let made = answer(sent(|| agent().post(self.register.as_str()).send_json(json!({
            "client_name": "Eva", "redirect_uris": [redirect], "token_endpoint_auth_method": "none",
            "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
        }))))
        .map_err(|e| e.words(self.site()))?;
        let text = |name: &str| made[name].as_str().filter(|t| !t.is_empty()).map(str::to_string);
        let client = Client { id: text("client_id").ok_or("The app did not let Eva start a sign-in. Use a key instead.")?, secret: text("client_secret") };
        let (verifier, state) = (random()?, random()?);
        let mut open = self.authorize.clone();
        open.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &client.id)
            .append_pair("redirect_uri", &redirect)
            .append_pair("state", &state)
            .append_pair("code_challenge", &URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())))
            .append_pair("code_challenge_method", "S256")
            .append_pair("resource", self.server.as_str());
        if !self.scope.is_empty() {
            open.query_pairs_mut().append_pair("scope", &self.scope);
        }
        let card = Card { app: app.into(), back };
        Ok(Waiting { open: open.into(), offer: self, listener, redirect, client, verifier, state, card })
    }
}

impl Waiting {
    /// Wait for the browser and fetch the sign-in. Returns the value for the field [`SLOT`].
    pub fn finish(self, longest: Duration, stop: &AtomicBool) -> Result<String, String> {
        let end = Instant::now() + longest;
        let (done, state) = loop {
            if Instant::now() >= end || stop.load(Ordering::Acquire) {
                break (Err("Nobody signed in, so Eva stopped waiting. Start again.".into()), State::Late);
            }
            let Ok((mut browser, _)) = self.listener.accept() else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let Some(code) = asked_for(&mut browser).and_then(|page| self.code_in(&page)) else {
                self.card.show(&mut browser, &State::Elsewhere);
                continue;
            };
            let done = code.and_then(|code| self.exchange(&code));
            page::send_on(&mut browser, page::DONE);
            let state = done.as_ref().map_or_else(|why: &String| State::Refused(why.clone()), |_| State::SignedIn);
            break (done, state);
        };
        let on_its_way = !matches!(state, State::Late);
        let (shown, seen) = mpsc::channel();
        let Self { listener, card, .. } = self;
        std::thread::spawn(move || afterwards(&listener, &card, &state, &shown));
        if on_its_way {
            // The command line ends soon after this, and the page with it.
            let _ = seen.recv_timeout(Duration::from_secs(2));
        }
        done
    }

    /// `None` when this is not the answer Eva waits for.
    fn code_in(&self, page: &Url) -> Option<Result<String, String>> {
        let value = |name: &str| page.query_pairs().find(|(n, _)| n == name).map(|(_, v)| v.into_owned());
        if page.path() != "/callback" || value("state").as_deref() != Some(&self.state) {
            return None;
        }
        if value("iss").is_some_and(|issuer| !same(&issuer, &self.offer.issuer)) {
            return Some(Err("The answer came from another sign-in service.".into()));
        }
        if let Some(code) = value("code").filter(|c| !c.is_empty()) {
            return Some(Ok(code));
        }
        // Only the names of the standard count. The service can write anything else beside them.
        let (app, site) = (&self.card.app, self.offer.site());
        Some(Err(match value("error").as_deref() {
            Some("access_denied") => format!("The sign-in was refused, by you or by {app}."),
            Some("server_error" | "temporarily_unavailable") => format!("{site} has a problem at the moment. Try again later."),
            Some("invalid_request" | "unauthorized_client" | "invalid_scope" | "unsupported_response_type" | "invalid_target") => format!("{site} does not let Eva sign in this way. Use a key instead."),
            _ => format!("{app} did not sign you in."),
        }))
    }

    fn exchange(&self, code: &str) -> Result<String, String> {
        let form = [("grant_type", "authorization_code"), ("code", code), ("redirect_uri", &self.redirect), ("code_verifier", &self.verifier)];
        let (token, resource) = (self.offer.token.as_str(), self.offer.server.as_str());
        let made = ask_for_token(token, resource, &self.client, &form).map_err(|e| e.words(self.offer.site()))?;
        let client = Client { id: self.client.id.clone(), secret: self.client.secret.clone() };
        let saved = SignIn::made(&made, client, token.into(), resource.into(), None).ok_or("The app sent no usable sign-in. Try again.")?;
        Ok(saved.text())
    }
}

impl SignIn {
    /// `None` for a key that a person typed into the field.
    pub(crate) fn read(saved: &str) -> Option<Self> {
        serde_json::from_str(saved).ok()
    }

    pub(crate) fn text(&self) -> String {
        json!(self).to_string()
    }

    fn made(answer: &Value, client: Client, token: String, resource: String, before: Option<String>) -> Option<Self> {
        if !answer["token_type"].as_str().is_none_or(|t| t.eq_ignore_ascii_case("bearer")) {
            return None;
        }
        let text = |name: &str| answer[name].as_str().filter(|t| !t.is_empty() && !t.contains(char::is_control)).map(str::to_string);
        Some(Self {
            access: text("access_token")?,
            refresh: text("refresh_token").or(before),
            until: answer["expires_in"].as_i64().map(|s| now() + s.clamp(0, 10 * 365 * 86_400)),
            client, token, resource,
        })
    }

    pub(crate) fn fresh(&self) -> bool {
        self.until.is_none_or(|until| until > now() + MARGIN)
    }

    pub(crate) fn renewed(self) -> Result<Self, Error> {
        let ended = || Error::missing_key("Your sign-in has ended. Sign in again in Plugins, or with `eva mcp add`.");
        let old = self.refresh.ok_or_else(ended)?;
        let form = [("grant_type", "refresh_token"), ("refresh_token", old.as_str())];
        let made = match ask_for_token(&self.token, &self.resource, &self.client, &form) {
            Ok(made) => made,
            Err(Failure::Refused(_)) => return Err(ended()),
            Err(Failure::NoAnswer) => return Err(Error::validation("The sign-in service of this app does not answer. Try again later.")),
        };
        Self::made(&made, self.client, self.token, self.resource, Some(old)).ok_or_else(ended)
    }
}

enum Failure {
    /// Holds the short code of the standard, such as `invalid_grant`, and nothing else.
    Refused(String),
    NoAnswer,
}

impl Failure {
    fn words(&self, site: &str) -> String {
        match self {
            Self::Refused(code) => format!("{site} refused the sign-in{}. Try again, or use a key.", if code.is_empty() { String::new() } else { format!(" ({code})") }),
            Self::NoAnswer => format!("{site} does not answer. Try again later."),
        }
    }
}

fn ask_for_token(token: &str, resource: &str, client: &Client, form: &[(&str, &str)]) -> Result<Value, Failure> {
    let mut form = form.to_vec();
    form.extend([("client_id", client.id.as_str()), ("resource", resource)]);
    if let Some(secret) = &client.secret {
        form.push(("client_secret", secret));
    }
    answer(agent().post(token).set("Accept", "application/json").send_form(&form))
}

fn agent() -> ureq::Agent {
    // A redirect could carry a code or a token to another place.
    ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(15)).build()
}

#[allow(clippy::result_large_err)]
fn answer(sent: Result<ureq::Response, ureq::Error>) -> Result<Value, Failure> {
    let read = |response: ureq::Response| {
        let mut text = Vec::new();
        response.into_reader().take(MAX_ANSWER).read_to_end(&mut text).ok()?;
        serde_json::from_slice::<Value>(&text).ok()
    };
    match sent {
        Ok(response) => read(response).ok_or(Failure::Refused(String::new())),
        Err(ureq::Error::Status(500.., _)) | Err(ureq::Error::Transport(_)) => Err(Failure::NoAnswer),
        Err(ureq::Error::Status(_, response)) => {
            let code = read(response).and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or_default();
            Err(Failure::Refused(code.chars().filter(|c| c.is_ascii_lowercase() || *c == '_').take(40).collect()))
        }
    }
}

fn get(page: &Url) -> Option<Value> {
    answer(sent(|| agent().get(page.as_str()).set("Accept", "application/json").call())).ok().filter(Value::is_object)
}

/// What the server says when nobody is signed in.
fn challenge(server: &Url) -> String {
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "eva", "version": env!("CARGO_PKG_VERSION")}}});
    match sent(|| agent().post(server.as_str()).set("Accept", "application/json, text/event-stream").send_json(hello)) {
        Err(ureq::Error::Status(401, response)) => response.header("WWW-Authenticate").unwrap_or_default().chars().take(4000).collect(),
        _ => String::new(),
    }
}

/// One `name="value"` of a `WWW-Authenticate` header.
fn parameter(header: &str, name: &str) -> Option<String> {
    header.match_indices(name).find_map(|(at, _)| {
        let starts = at == 0 || header[..at].ends_with([' ', ',']);
        let value = header[at + name.len()..].strip_prefix("=\"").filter(|_| starts)?;
        value.split_once('"').map(|(value, _)| value.to_string()).filter(|v| !v.is_empty())
    })
}

/// A web address Eva may contact or show for this server: https, without a name or password in
/// it. Only a server on this computer can send Eva to this computer, and only it may use http.
fn safe(address: &str, server: Option<&Url>) -> Option<Url> {
    let url = Url::parse(address).ok()?;
    let here = server.unwrap_or(&url);
    let allowed = if private(&url) { private(here) } else { url.scheme() == "https" };
    (matches!(url.scheme(), "http" | "https") && allowed && url.username().is_empty() && url.password().is_none() && url.fragment().is_none()).then_some(url)
}

fn private(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(name)) => name == "localhost" || name.ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unspecified() || ip.to_ipv4_mapped().is_some() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80,
        None => true,
    }
}

/// The places at which a service describes itself, the one for its own path first.
fn well_known(at: &Url, name: &str) -> Vec<Url> {
    let path = at.path().trim_end_matches('/');
    let mut pages = vec![format!("/.well-known/{name}{path}")];
    if !path.is_empty() {
        pages.extend([format!("{path}/.well-known/{name}"), format!("/.well-known/{name}")]);
    }
    pages.iter().filter_map(|page| at.join(page).ok()).collect()
}

fn same(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// Whether a sign-in for `resource` is meant for this server.
fn covers(resource: &str, server: &Url) -> bool {
    Url::parse(resource).is_ok_and(|r| {
        let path = r.path().trim_end_matches('/');
        r.origin() == server.origin() && server.path().strip_prefix(path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

fn random() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|_| "This computer gave Eva no random numbers. Try again.")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Answer a reload, a second press on the link and a press that came too late. Knows no secret.
fn afterwards(listener: &TcpListener, card: &Card, state: &State, shown: &mpsc::Sender<()>) {
    let end = Instant::now() + AFTERWARDS;
    while Instant::now() < end {
        let Ok((mut browser, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let asked = asked_for(&mut browser);
        match (asked.as_ref().map(Url::path), state) {
            (Some("/callback"), _) => page::send_on(&mut browser, page::AGAIN),
            (Some(page::DONE), state) => card.show(&mut browser, state),
            (Some(page::AGAIN), State::SignedIn) => card.show(&mut browser, &State::Used),
            (Some(page::AGAIN), _) => card.show(&mut browser, &State::Late),
            _ => card.show(&mut browser, &State::Elsewhere),
        }
        let _ = shown.send(());
    }
}

/// The page a browser asks this computer for.
fn asked_for(browser: &mut TcpStream) -> Option<Url> {
    browser.set_nonblocking(false).ok()?;
    browser.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut head = Vec::new();
    let mut part = [0u8; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = browser.read(&mut part).ok().filter(|n| *n > 0)?;
        head.extend_from_slice(&part[..n]);
        if head.len() > 32 * 1024 {
            return None;
        }
    }
    let line = std::str::from_utf8(&head).ok()?.lines().next()?;
    let page = line.strip_prefix("GET /")?.split(' ').next()?;
    Url::parse("http://127.0.0.1/").ok()?.join(&format!("/{}", page.trim_start_matches('/'))).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_server_on_this_computer_can_send_eva_to_this_computer() {
        let remote = Url::parse("https://mcp.example.com/mcp").unwrap();
        for bad in ["http://example.com/a", "https://127.0.0.1/a", "https://[::1]/a", "https://localhost/a", "https://192.168.0.1/a", "javascript:alert(1)", "https://user:pass@example.com/", "file:///etc/hosts"] {
            assert!(safe(bad, Some(&remote)).is_none(), "{bad}");
        }
        assert!(safe("https://login.example.com/authorize", Some(&remote)).is_some());
        let local = Url::parse("http://127.0.0.1:9000/mcp").unwrap();
        assert!(safe("http://127.0.0.1:9001/token", Some(&local)).is_some());
        assert!(safe("http://example.com/token", Some(&local)).is_none());
    }

    #[test]
    fn a_sign_in_is_only_for_the_server_that_asked() {
        let server = Url::parse("https://mcp.example.com/team/mcp").unwrap();
        for (resource, good) in [("https://mcp.example.com/team/mcp", true), ("https://mcp.example.com/", true), ("https://mcp.example.com/te", false), ("https://other.example.com/team/mcp", false)] {
            assert_eq!(covers(resource, &server), good, "{resource}");
        }
        let header = r#"Bearer error="invalid_token", resource_metadata="https://mcp.example.com/.well-known/x", scope="read write""#;
        assert_eq!(parameter(header, "resource_metadata").as_deref(), Some("https://mcp.example.com/.well-known/x"));
        assert_eq!(parameter(header, "scope").as_deref(), Some("read write"));
        assert_eq!(parameter(header, "metadata"), None);
    }
}

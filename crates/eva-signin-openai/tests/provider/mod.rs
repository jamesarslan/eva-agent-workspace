//! A made-up OpenAI on this computer: its sign-in service and its list of models. The two keys
//! beside this file were made for these tests and open nothing.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use eva_signin_openai::{Accounts, Clock, Files, Held, Place, Said, Signed, Trouble, Waiting, Web, Wire};
use ring::hmac;
use ring::rand::SystemRandom;
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};
use serde_json::{json, Value};
use url::Url;

pub const KEY_DER: &[u8] = include_bytes!("made-up-key.der");
pub const OTHER_KEY_DER: &[u8] = include_bytes!("made-up-other-key.der");
pub const FULL_SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
pub const NO_PLAN_SCOPE: &str = "openid profile email offline_access resource.invoke";

#[derive(Clone, Debug)]
pub struct Request { pub method: String, pub path: String, pub headers: BTreeMap<String, String>, pub form: BTreeMap<String, String> }
#[derive(Clone)]
pub enum Answer { Json(u16, Value), Redirect(u16, String), Close }

#[derive(Clone)]
pub struct FakeClock(Arc<Mutex<(u64, Vec<Duration>)>>);
impl FakeClock {
    pub fn new(now: u64) -> Self { Self(Arc::new(Mutex::new((now, Vec::new())))) }
    pub fn set(&self, now: u64) { self.0.lock().unwrap().0 = now; }
    pub fn advance(&self, secs: u64) { self.0.lock().unwrap().0 += secs; }
    pub fn sleeps(&self) -> Vec<Duration> { self.0.lock().unwrap().1.clone() }
}
impl Clock for FakeClock {
    fn now(&self) -> u64 { self.0.lock().unwrap().0 }
    fn sleep(&self, time: Duration) { self.0.lock().unwrap().1.push(time); }
}

#[derive(Default)]
struct Mem { files: BTreeMap<String, String>, fail_writes: bool, held: BTreeSet<String> }
#[derive(Clone, Default)]
pub struct Memory(Arc<(Mutex<Mem>, Condvar)>);
struct MemHeld(String, Arc<(Mutex<Mem>, Condvar)>);
impl Held for MemHeld {}
impl Drop for MemHeld {
    fn drop(&mut self) { self.1 .0.lock().unwrap().held.remove(&self.0); self.1 .1.notify_all(); }
}
impl Memory {
    pub fn fail_writes(&self, fail: bool) { self.0 .0.lock().unwrap().fail_writes = fail; }
    pub fn files(&self) -> BTreeMap<String, String> { self.0 .0.lock().unwrap().files.clone() }
    pub fn text(&self, id: &str) -> String { self.0 .0.lock().unwrap().files[&format!("{id}.json")].clone() }
}
impl Files for Memory {
    fn names(&self) -> std::io::Result<Vec<String>> { Ok(self.0 .0.lock().unwrap().files.keys().cloned().collect()) }
    fn read(&self, name: &str) -> std::io::Result<Option<String>> { Ok(self.0 .0.lock().unwrap().files.get(name).cloned()) }
    fn write(&self, name: &str, text: &str) -> std::io::Result<()> {
        let mut s = self.0 .0.lock().unwrap();
        if s.fail_writes { return Err(std::io::Error::other("disk refused write")); }
        s.files.insert(name.into(), text.into());
        Ok(())
    }
    fn remove(&self, name: &str) -> std::io::Result<()> { self.0 .0.lock().unwrap().files.remove(name); Ok(()) }
    fn hold(&self, name: &str) -> std::io::Result<Box<dyn Held>> {
        let mut s = self.0 .0.lock().unwrap();
        while !s.held.insert(name.into()) { s = self.0 .1.wait(s).unwrap(); }
        Ok(Box::new(MemHeld(name.into(), Arc::clone(&self.0))))
    }
}

#[derive(Default)]
struct WireState { calls: Vec<String>, next: VecDeque<Result<Said, Trouble>> }
#[derive(Clone, Default)]
pub struct FakeWire(Arc<Mutex<WireState>>);
impl FakeWire {
    pub fn calls(&self) -> Vec<String> { self.0.lock().unwrap().calls.clone() }
    fn call(&self, line: String) -> Result<Said, Trouble> {
        let mut s = self.0.lock().unwrap();
        s.calls.push(line);
        s.next.pop_front().unwrap_or(Err(Trouble::Away))
    }
}
impl Wire for FakeWire {
    fn post(&self, address: &str, _form: &[(&str, &str)]) -> Result<Said, Trouble> { self.call(format!("POST {address}")) }
    fn get(&self, address: &str, _token: Option<&str>) -> Result<Said, Trouble> { self.call(format!("GET {address}")) }
}

pub struct State {
    pub sub: String, pub email: String, pub scope: String, pub expires_in: u64,
    pub earliest_refresh_at: Option<u64>, pub token_pause: Duration, pub jwks: Option<Value>, pub models: Value,
    address: String, clock: FakeClock, requests: Vec<Request>, queued: BTreeMap<String, VecDeque<Answer>>,
    seq: u64, active_refresh: BTreeSet<String>, used_refresh: BTreeSet<String>,
}

pub struct Provider { address: String, state: Arc<Mutex<State>>, stop: Arc<AtomicBool>, handle: Option<JoinHandle<()>> }
impl Provider {
    pub fn start(clock: FakeClock) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let state = Arc::new(Mutex::new(State {
            sub: "user-1".into(), email: "person@example.com".into(), scope: FULL_SCOPE.into(),
            expires_in: 3600, earliest_refresh_at: None, token_pause: Duration::ZERO, jwks: None,
            models: json!({"models": []}), address: address.clone(), clock, requests: Vec::new(),
            queued: BTreeMap::new(), seq: 0, active_refresh: BTreeSet::new(), used_refresh: BTreeSet::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, fl) = (Arc::clone(&state), Arc::clone(&stop));
        Self { address, state, stop, handle: Some(thread::spawn(move || serve(listener, st, fl))) }
    }
    pub fn address(&self) -> &str { &self.address }
    pub fn place(&self) -> Place { Place::made_up(&self.address).unwrap() }
    pub fn accounts(&self, files: impl Files + 'static) -> Arc<Accounts> {
        Accounts::with(self.place(), Box::<Web>::default(), Box::new(self.state.lock().unwrap().clock.clone()), Box::new(files))
    }
    pub fn cfg(&self, f: impl FnOnce(&mut State)) { f(&mut self.state.lock().unwrap()); }
    pub fn queue(&self, path: &str, answer: Answer) { self.state.lock().unwrap().queued.entry(path.into()).or_default().push_back(answer); }
    pub fn requests(&self) -> Vec<Request> { self.state.lock().unwrap().requests.clone() }
    pub fn count(&self, path: &str) -> usize { self.requests().into_iter().filter(|r| r.path == path).count() }
    pub fn clear_requests(&self) { self.state.lock().unwrap().requests.clear(); }
    pub fn claims(&self, client: &str, nonce: &str) -> Value {
        let s = self.state.lock().unwrap();
        let now = s.clock.now();
        json!({"iss": s.address, "sub": s.sub, "email": s.email, "aud": client, "nonce": nonce, "iat": now, "exp": now + 3600})
    }
    pub fn sign_in(&self, accounts: &Arc<Accounts>, id: Option<&str>, turn_on: bool, client_id: &str) -> Signed {
        let (res, status) = run_browser(accounts.begin(id, turn_on).unwrap(), client_id, &[]);
        assert_eq!(status, 200);
        res.unwrap()
    }
}
impl Drop for Provider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() { let _ = handle.join(); }
    }
}

pub fn env() -> (FakeClock, Provider, Memory, Arc<Accounts>) {
    let clock = FakeClock::new(1_700_000_000);
    let (p, files) = (Provider::start(clock.clone()), Memory::default());
    let accounts = p.accounts(files.clone());
    (clock, p, files, accounts)
}

pub fn run_browser(waiting: Waiting, client_id: &str, overrides: &[(&str, Option<&str>)]) -> (Result<Signed, Trouble>, u16) {
    let (url, cid) = (waiting.address().to_string(), client_id.to_string());
    let ov: Vec<(String, Option<String>)> = overrides.iter().map(|(k, v)| ((*k).into(), v.map(str::to_string))).collect();
    let t = thread::spawn(move || {
        let refs: Vec<(&str, Option<&str>)> = ov.iter().map(|(k, v)| (k.as_str(), v.as_deref())).collect();
        browser_with(&url, &cid, &refs).0
    });
    (waiting.finish(Duration::from_secs(5), &AtomicBool::new(false)), t.join().unwrap())
}

fn der_tlv(b: &[u8], tag: u8) -> (&[u8], &[u8]) {
    assert_eq!(b[0], tag);
    let (len, rest) = if b[1] < 0x80 { (b[1] as usize, &b[2..]) } else {
        let n = (b[1] & 0x7f) as usize;
        (b[2..2 + n].iter().fold(0usize, |a, &x| (a << 8) | x as usize), &b[2 + n..])
    };
    (&rest[..len], &rest[len..])
}

pub fn jwk(kid: &str, der: &[u8]) -> Value {
    let pair = RsaKeyPair::from_pkcs8(der).unwrap();
    let (seq, _) = der_tlv(pair.public().as_ref(), 0x30);
    let ((n, rest), enc) = (der_tlv(seq, 0x02), |x: &[u8]| URL_SAFE_NO_PAD.encode(x.strip_prefix(&[0]).unwrap_or(x)));
    let (e, _) = der_tlv(rest, 0x02);
    json!({"kty": "RSA", "kid": kid, "alg": "RS256", "use": "sig", "n": enc(n), "e": enc(e)})
}

pub fn sign_rs256(head: &Value, claims: &Value, der: &[u8]) -> String {
    let (pair, msg) = (RsaKeyPair::from_pkcs8(der).unwrap(), format!("{}.{}", b64_json(head), b64_json(claims)));
    let mut sig = vec![0u8; pair.public().modulus_len()];
    pair.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), msg.as_bytes(), &mut sig).unwrap();
    format!("{msg}.{}", URL_SAFE_NO_PAD.encode(sig))
}

pub fn sign_hs256_with_pub(head: &Value, claims: &Value) -> String {
    let (pair, msg) = (RsaKeyPair::from_pkcs8(KEY_DER).unwrap(), format!("{}.{}", b64_json(head), b64_json(claims)));
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, pair.public().as_ref()), msg.as_bytes());
    format!("{msg}.{}", URL_SAFE_NO_PAD.encode(tag.as_ref()))
}

pub fn b64_json(v: &Value) -> String { URL_SAFE_NO_PAD.encode(serde_json::to_vec(v).unwrap()) }
pub fn query(address: &str) -> BTreeMap<String, String> { Url::parse(address).unwrap().query_pairs().into_owned().collect() }
pub fn browser(address: &str, client_id: &str) -> (u16, String) { browser_with(address, client_id, &[]) }

pub fn browser_with(address: &str, client_id: &str, overrides: &[(&str, Option<&str>)]) -> (u16, String) {
    let q = query(address);
    let mut params: BTreeMap<String, String> = BTreeMap::from([
        ("code".into(), format!("c.{}", q.get("nonce").map(String::as_str).unwrap_or_default())),
        ("state".into(), q.get("state").cloned().unwrap_or_default()),
        ("client_id".into(), client_id.into()),
        ("scope".into(), q.get("scope").cloned().unwrap_or_default()),
    ]);
    for (k, v) in overrides { if let Some(val) = v { params.insert((*k).into(), (*val).into()); } else { params.remove(*k); } }
    let back = Url::parse_with_params(&q["redirect_uri"], params).unwrap();
    let resp = match ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(5)).build().get(back.as_str()).call() {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("callback failed: {e}"),
    };
    (resp.status(), resp.into_string().unwrap_or_default())
}

fn serve(listener: TcpListener, state: Arc<Mutex<State>>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => { let st = Arc::clone(&state); thread::spawn(move || handle(stream, st)); }
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(5)),
            Err(_) => break,
        }
    }
}

fn handle(mut stream: TcpStream, state: Arc<Mutex<State>>) {
    let _ = (stream.set_nonblocking(false), stream.set_read_timeout(Some(Duration::from_secs(5))), stream.set_write_timeout(Some(Duration::from_secs(5))));
    let Some(req) = read_request(&mut stream) else { return };
    let pause = { let s = state.lock().unwrap(); if req.path == "/api/accounts/oauth/token" { s.token_pause } else { Duration::ZERO } };
    if !pause.is_zero() { thread::sleep(pause); }
    let answer = {
        let mut s = state.lock().unwrap();
        s.requests.push(req.clone());
        s.queued.get_mut(&req.path).and_then(VecDeque::pop_front).unwrap_or_else(|| default_answer(&mut s, &req))
    };
    match answer {
        Answer::Close => {}
        Answer::Json(status, body) => {
            let bytes = serde_json::to_vec(&body).unwrap();
            let head = format!("HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
            let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&bytes));
        }
        Answer::Redirect(status, loc) => { let _ = write!(stream, "HTTP/1.1 {status} Found\r\nLocation: {loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"); }
    }
}

fn default_answer(s: &mut State, req: &Request) -> Answer {
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/.well-known/jwks.json") => Answer::Json(200, s.jwks.clone().unwrap_or_else(|| json!({"keys": [jwk("k1", KEY_DER)]}))),
        ("GET", "/.well-known/openid-configuration") => Answer::Json(200, json!({"issuer": s.address, "revocation_endpoint": format!("{}/api/accounts/oauth/revoke", s.address)})),
        ("POST", "/api/accounts/oauth/token") => {
            let grant = req.form.get("grant_type").map(String::as_str).unwrap_or("");
            if grant == "refresh_token" {
                let rt = req.form.get("refresh_token").cloned().unwrap_or_default();
                if s.used_refresh.contains(&rt) { return Answer::Json(400, json!({"error": "refresh_token_reused"})); }
                if !s.active_refresh.remove(&rt) { return Answer::Json(400, json!({"error": "invalid_refresh_token"})); }
                s.used_refresh.insert(rt);
            }
            s.seq += 1;
            let (access, refresh) = (format!("acc-secret-{}", s.seq), format!("ref-secret-{}", s.seq));
            s.active_refresh.insert(refresh.clone());
            let mut body = json!({"access_token": access, "refresh_token": refresh, "expires_in": s.expires_in, "scope": s.scope});
            if let Some(at) = s.earliest_refresh_at { body["earliest_refresh_at"] = json!(at); }
            if grant == "authorization_code" {
                let (client, nonce) = (req.form.get("client_id").map(String::as_str).unwrap_or(""), req.form.get("code").and_then(|c| c.strip_prefix("c.")).unwrap_or(""));
                let now = s.clock.now();
                let claims = json!({"iss": s.address, "sub": s.sub, "email": s.email, "aud": client, "nonce": nonce, "iat": now, "exp": now + 3600});
                body["id_token"] = json!(sign_rs256(&json!({"alg": "RS256", "kid": "k1"}), &claims, KEY_DER));
            }
            Answer::Json(200, body)
        }
        ("POST", "/api/accounts/oauth/revoke") => {
            if let Some(rt) = req.form.get("token") { if s.active_refresh.remove(rt) { s.used_refresh.insert(rt.clone()); } }
            Answer::Json(200, json!({}))
        }
        ("GET", "/v1/models") => Answer::Json(200, s.models.clone()),
        _ => Answer::Json(404, json!({"error": "not_found"})),
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let (mut buf, mut chunk) = (Vec::new(), [0u8; 2048]);
    let split = loop {
        let n = stream.read(&mut chunk).ok().filter(|n| *n > 0)?;
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break pos + 4; }
    };
    let mut lines = std::str::from_utf8(&buf[..split]).ok()?.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.into(), first.next()?.split('?').next()?.into());
    let headers: BTreeMap<String, String> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().into())).collect();
    let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    while buf.len() < split + len { let n = stream.read(&mut chunk).ok().filter(|n| *n > 0)?; buf.extend_from_slice(&chunk[..n]); }
    Some(Request { method, path, headers, form: url::form_urlencoded::parse(&buf[split..split + len]).into_owned().collect() })
}

//! The sign-in that OpenRouter offers to every program: the person says yes on its page, and Eva
//! gets a key of her own for that account. The page shows a code, or brings it back to an address
//! on this computer.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use sha2::{Digest, Sha256};
use std::time::Duration;

/// How long the code of the page is good.
pub const GOOD_FOR: Duration = Duration::from_secs(600);
const PAGE: &str = "https://openrouter.ai/auth";
const KEYS: &str = "https://openrouter.ai/api/v1/auth/keys";

/// One sign-in. Without its secret part the code of the page is worth nothing.
pub struct Begun {
    verifier: String,
    state: String,
}

/// Where the page brings its answer on this computer.
pub const BACK: &str = "/back";

/// What a browser brought back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Code(String),
    /// The person said no on the page.
    No,
    /// Nothing that belongs to this sign-in.
    Other,
}

/// What OpenRouter answered to a code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoKey {
    /// The code is wrong, was used, or is too old.
    Code,
    Away,
}

/// Letters that nobody can guess. `None` when the computer gives no random numbers.
pub fn random() -> Option<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).ok()?;
    Some(URL_SAFE_NO_PAD.encode(bytes))
}

impl Begun {
    /// `None` when the computer gives no random numbers.
    pub fn new() -> Option<Self> {
        Some(Self { verifier: random()?, state: random()? })
    }

    /// The page to open. With `back`, an address on this computer, it brings the code there itself.
    pub fn page(&self, back: Option<&str>) -> String {
        let page = page_for(&self.verifier);
        let Some(back) = back else { return page };
        let mut page = url::Url::parse(&page).expect("the address made above");
        page.query_pairs_mut().append_pair("callback_url", back).append_pair("state", &self.state);
        page.into()
    }

    /// What the page says in what the browser asked of this computer.
    pub fn answer_in(&self, asked: &str) -> Answer {
        let Some(url) = url::Url::parse("http://localhost").ok().and_then(|here| here.join(asked).ok()) else { return Answer::Other };
        let value = |name: &str| url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned());
        let state = value("state");
        let mine = state.as_deref() == Some(self.state.as_str());
        if url.path() != BACK {
            return Answer::Other;
        }
        match value("code").filter(|code| mine && is_code(code)) {
            Some(code) => Answer::Code(code),
            // OpenRouter does not say to which sign-in a no belongs.
            None if value("error").is_some() && (mine || state.is_none()) => Answer::No,
            None => Answer::Other,
        }
    }

    /// Change the code for a key.
    pub fn key(&self, code: &str) -> Result<String, NoKey> {
        key_for(&self.verifier, code)
    }
}

/// What the page may know of the secret part.
pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// The page that shows a code. Only who has `verifier` can use it.
pub fn page_for(verifier: &str) -> String {
    format!("{PAGE}?code_challenge={}&code_challenge_method=S256&key_label=Eva", challenge(verifier))
}

/// Change the code of the page for a key.
pub fn key_for(verifier: &str, code: &str) -> Result<String, NoKey> {
    key_at(KEYS, verifier, code)
}

fn key_at(address: &str, verifier: &str, code: &str) -> Result<String, NoKey> {
    let code = &code_of(code.trim());
    if !is_code(code) {
        return Err(NoKey::Code);
    }
    let agent = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(15)).try_proxy_from_env(address == KEYS).build();
    let body = serde_json::json!({"code": code, "code_verifier": verifier, "code_challenge_method": "S256"});
    let answer = match agent.post(address).send_json(body) {
        Ok(answer) => answer,
        Err(ureq::Error::Status(400..=404, _)) => return Err(NoKey::Code),
        Err(_) => return Err(NoKey::Away),
    };
    let answer: serde_json::Value = answer.into_json().map_err(|_| NoKey::Away)?;
    answer["key"].as_str().filter(|key| is_key(key)).map(str::to_string).ok_or(NoKey::Away)
}

/// The code in an address that somebody copied whole from the browser.
fn code_of(pasted: &str) -> String {
    let code = |url: url::Url| url.query_pairs().find(|(key, _)| key == "code").map(|(_, value)| value.into_owned());
    url::Url::parse(pasted).ok().and_then(code).unwrap_or_else(|| pasted.into())
}

/// Whether this can be a code of the page. A whole address is none.
pub fn is_code(code: &str) -> bool {
    (1..=2048).contains(&code.len()) && !code.contains("://") && code.bytes().all(|b| b.is_ascii_graphic())
}

/// Whether this can be a key at all.
pub fn is_key(key: &str) -> bool {
    (8..=1024).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn the_page_gets_the_challenge_and_never_the_secret() {
        let begun = Begun { verifier: "demo-verifier".into(), state: "demo-state".into() };
        let page = begun.page(None);
        assert!(page.starts_with("https://openrouter.ai/auth?code_challenge=") && page.contains("code_challenge_method=S256"));
        assert!(!page.contains("demo-verifier") && !page.contains("callback_url") && !page.contains("state"));
        let page = begun.page(Some("http://localhost:4000/back"));
        assert!(page.contains("callback_url=http%3A%2F%2Flocalhost%3A4000%2Fback") && page.contains("state=demo-state"), "{page}");
        assert_ne!(Begun::new().unwrap().verifier, Begun::new().unwrap().verifier);
    }

    #[test]
    fn only_the_answer_to_this_sign_in_counts() {
        let begun = Begun { verifier: "v".into(), state: "mine".into() };
        assert_eq!(begun.answer_in("/back?code=demo-code&state=mine"), Answer::Code("demo-code".into()));
        for other in ["/back?code=demo-code&state=other", "/back?code=demo-code", "/back?state=mine", "/other?code=demo-code&state=mine", "/back?error=access_denied&state=other", "/favicon.ico", ""] {
            assert_eq!(begun.answer_in(other), Answer::Other, "{other}");
        }
        for no in ["/back?error=access_denied", "/back?error=access_denied&state=mine"] {
            assert_eq!(begun.answer_in(no), Answer::No, "{no}");
        }
        assert_eq!(code_of("https://openrouter.ai/auth/done?code=demo-code&x=1"), "demo-code");
        assert_eq!(code_of("demo-code"), "demo-code");
        assert!(!is_code("https://example.com/?code=1") && !is_code("two words") && !is_code(""));
    }

    #[test]
    fn a_code_becomes_a_key_or_says_why_not() {
        let answer = |status: &'static str, body: &'static str| {
            let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = format!("http://{}/keys", server.local_addr().unwrap());
            let heard = std::thread::spawn(move || {
                let (mut stream, _) = server.accept().unwrap();
                let mut asked = Vec::new();
                let mut part = [0; 2048];
                while !String::from_utf8_lossy(&asked).contains("code_verifier") {
                    let count = stream.read(&mut part).unwrap();
                    asked.extend_from_slice(&part[..count]);
                }
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                String::from_utf8_lossy(&asked).into_owned()
            });
            (key_at(&address, "demo-verifier", " demo-code "), heard.join().unwrap())
        };
        let (key, asked) = answer("200 OK", r#"{"key":"demo-key-123"}"#);
        assert_eq!(key.unwrap(), "demo-key-123");
        assert!(asked.contains(r#""code":"demo-code""#) && asked.contains(r#""code_verifier":"demo-verifier""#));
        assert_eq!(answer("403 Forbidden", "{}").0, Err(NoKey::Code));
        assert_eq!(answer("500 Internal Server Error", "{}").0, Err(NoKey::Away));
        assert_eq!(key_at("http://127.0.0.1:1/keys", "demo-verifier", "no code"), Err(NoKey::Code));
    }
}

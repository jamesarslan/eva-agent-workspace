//! The page a browser gets from this computer after a sign-in. It is one answer: no script and
//! nothing from another place. It never repeats anything the browser or the app sent.

use std::io::Write;
use std::net::TcpStream;

/// What every page of one sign-in shows.
pub(super) struct Card {
    /// The app as a person knows it.
    pub app: String,
    /// Eva's own address on this computer, when the browser came from there.
    pub back: Option<String>,
}

pub(super) enum State {
    SignedIn,
    /// Holds one of Eva's own sentences.
    Refused(String),
    /// The page was opened again after a finished sign-in.
    Used,
    /// Eva no longer waits for this sign-in.
    Late,
    Elsewhere,
}

const MARK: &str = r##"<svg viewBox="230 230 564 564" aria-hidden="true"><path d="M292 512H732A220 220 0 1 0 608.4 709.7" fill="none" stroke="currentColor" stroke-width="96" stroke-linecap="round" stroke-linejoin="round"/><circle cx="700.6" cy="625.3" r="46"/></svg>"##;

/// The colours of Eva's own pages.
const STYLE: &str = "\
:root{color-scheme:light dark;--bg:#fcfcfc;--card:#fff;--line:#e3e7e9;--text:#191f24;--soft:#515f68;--accent:#08776b;--on:#fff}\
@media(prefers-color-scheme:dark){:root{--bg:#151718;--card:#1c1f21;--line:#303638;--text:#f3f5f5;--soft:#b1bdc1;--accent:#74d6c6;--on:#072e2c}}\
*{box-sizing:border-box}\
body{margin:0;min-height:100vh;display:grid;place-items:center;padding:20px;background:var(--bg);color:var(--text);font:16px/1.5 system-ui,-apple-system,\"Segoe UI\",Roboto,sans-serif}\
main{width:min(420px,100%);padding:32px 28px;border:1px solid var(--line);border-radius:15px;background:var(--card);text-align:center;overflow-wrap:anywhere}\
svg{width:36px;height:36px}\
circle{fill:var(--accent)}\
h1{margin:14px 0 6px;font-size:20px;font-weight:600}\
p{margin:0;color:var(--soft)}\
a{display:inline-block;margin-top:20px;padding:10px 18px;border-radius:9px;background:var(--accent);color:var(--on);font-size:14px;font-weight:600;text-decoration:none}\
a:focus-visible{outline:2px solid var(--text);outline-offset:2px}";

impl Card {
    pub fn show(&self, browser: &mut TcpStream, state: &State) {
        let (status, text) = match state {
            State::SignedIn => ("200 OK", format!("You are signed in to {}. You can close this page and go back to Eva.", self.app)),
            State::Refused(why) => ("400 Bad Request", format!("{why} You can close this page and start again in Eva.")),
            State::Used => ("410 Gone", format!("This sign-in is already done, and you are signed in to {}. You can close this page and go back to Eva.", self.app)),
            State::Late => ("410 Gone", "Eva no longer waits for this sign-in. Go back to Eva and start again.".into()),
            State::Elsewhere => ("404 Not Found", "This page is not part of a sign-in. You can close it.".into()),
        };
        let back = self.back.as_ref().map(|to| format!("<a href=\"{}\">Go back to Eva</a>", plain(to))).unwrap_or_default();
        let page = format!(
            "<!doctype html><html lang=en><head><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Eva</title><link rel=icon href=\"data:,\"><style>{STYLE}</style></head><body><main>{MARK}<h1>{}</h1><p>{}</p>{back}</main></body></html>",
            plain(&self.app), plain(&text),
        );
        let _ = write!(browser, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n{HEADERS}\r\n{page}", page.len());
    }
}

const HEADERS: &str = "Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; img-src data:; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\nConnection: close\r\n";

/// Where the result of a sign-in stands, and what a second visit gets.
pub(super) const DONE: &str = "/done";
pub(super) const AGAIN: &str = "/again";

/// Send the browser on, so that the code of the app leaves its address bar.
pub(super) fn send_on(browser: &mut TcpStream, to: &str) {
    let _ = write!(browser, "HTTP/1.1 303 See Other\r\nLocation: {to}\r\nContent-Length: 0\r\n{HEADERS}\r\n");
}

/// Text that stays text in a page.
fn plain(text: &str) -> String {
    text.chars().fold(String::new(), |mut out, c| {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
        out
    })
}

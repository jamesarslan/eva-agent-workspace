//! The sites an agent should be signed in to, and whether it is.
//!
//! The owner signs in by hand in an ordinary browser window. Afterwards Eva opens each site once
//! in the agent's own browser and looks whether it still asks for a sign-in. Eva reads no cookies
//! and no passwords for this, only what the page shows.
use super::{explanation, Result};
use crate::custom_routines::{self, site_allowed, site_host, MAX_SITES};
use crate::db::EvaDb;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

/// A browser that opens an address and tells what its page shows, and does nothing else there:
/// the agent's own one, or a tab of its own in the person's Chrome.
pub(crate) trait Pages: Send + Sync {
    fn open(&self, address: &str) -> std::result::Result<(), String>;
    /// Wait until the page has opened.
    fn wait(&self, cancel: &AtomicBool) -> std::result::Result<(), String>;
    /// The page as `page`, `text`, `links`, `login` and `robot`, with `loading` while more is on
    /// its way. `None` while the browser is between two pages.
    fn read(&self) -> std::result::Result<Option<Value>, String>;
}

/// What Eva knows about a site.
const NEW: &str = "new";
const OPEN: &str = "open";
pub(crate) const SIGNED_IN: &str = "signed_in";
pub(crate) const ASKS: &str = "asks";
pub(crate) const UNKNOWN: &str = "unknown";
const REFUSED: &str = "refused";

const TICK: Duration = Duration::from_millis(700);
/// How long one site may take to show what it is, and all of them together.
pub(crate) const PATIENCE: Duration = Duration::from_secs(15);
pub(crate) const TOTAL: Duration = Duration::from_secs(60);

/// Names that sites give to the address where people sign in.
const SIGN_IN_HOSTS: [&str; 9] = ["accounts", "account", "login", "signin", "auth", "oauth", "sso", "idp", "id"];
/// Google's apps that send a visitor to an advertisement instead of a sign-in page.
const GOOGLE_APPS: [&str; 8] = ["mail", "calendar", "drive", "docs", "contacts", "chat", "keep", "tasks"];
pub(crate) fn sign_in_host(host: &str) -> bool {
    host.split('.').next().is_some_and(|name| SIGN_IN_HOSTS.contains(&name))
}

pub(crate) fn init(c: &Connection) -> std::result::Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_sign_ins(
            dot_id TEXT NOT NULL, host TEXT NOT NULL, site TEXT NOT NULL, state TEXT NOT NULL,
            note TEXT NOT NULL, checked_at TEXT NOT NULL, PRIMARY KEY(dot_id,host)
        );",
    )
    .map_err(|e| e.to_string())
}

/// One site as somebody named it: a bare host or a full address.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Site {
    given: String,
    host: String,
    /// The https address to open. None when this is no public website.
    pub address: Option<String>,
}
impl Site {
    fn new(given: &str) -> Self {
        let text = given.trim();
        let full = if text.contains("://") { text.to_owned() } else { format!("https://{text}") };
        let address = url::Url::parse(&full).ok().and_then(|mut url| {
            if url.scheme() == "http" {
                url.set_scheme("https").ok()?;
            }
            site_host(url.as_str())?;
            Some(url.to_string()).filter(|address| address.len() <= 2048)
        });
        let host = address.as_deref().and_then(site_host).unwrap_or_else(|| text.chars().take(80).collect());
        Self { given: given.to_owned(), host, address }
    }
    fn row(&self, state: &str, note: &str, checked_at: &str) -> Value {
        json!({"site":self.given,"host":self.host,"state":state,"note":note,"checked_at":checked_at})
    }
    fn save(&self, db: &EvaDb, id: &str, state: &str, note: &str) -> Value {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        if let Some(address) = &self.address {
            remember(db, id, &self.host, address, state, note, &now);
        }
        self.row(state, note, &now)
    }
}

/// The pages for the sign-in window. Some sites greet a visitor with an advertisement, so the window
/// opens the page where people sign in, which leads on to the site. One Google sign-in is for all of
/// its sites, so Google is opened once.
pub(super) fn doors(sites: &[Site]) -> Vec<String> {
    let mut google = false;
    let door = |address: &str| {
        let host = site_host(address).unwrap_or_default();
        if !address.ends_with(&format!("{host}/")) {
            return Some(address.to_owned());
        }
        match host.as_str() {
            "slack.com" => Some("https://slack.com/signin".into()),
            "github.com" => Some("https://github.com/login".into()),
            _ if host.strip_suffix(".google.com").is_some_and(|name| GOOGLE_APPS.contains(&name)) => {
                (!std::mem::replace(&mut google, true)).then(|| {
                    url::Url::parse_with_params("https://accounts.google.com/ServiceLogin", [("continue", address)])
                        .map_or_else(|_| address.to_owned(), String::from)
                })
            }
            _ => Some(address.to_owned()),
        }
    };
    sites.iter().filter_map(|site| site.address.as_deref()).filter_map(door).collect()
}

fn remember(db: &EvaDb, id: &str, host: &str, site: &str, state: &str, note: &str, now: &str) {
    let saved = db.open_conn().and_then(|c| {
        c.execute(
            "INSERT INTO agent_sign_ins(dot_id,host,site,state,note,checked_at) VALUES(?1,?2,?3,?4,?5,?6)
             ON CONFLICT(dot_id,host) DO UPDATE SET site=excluded.site,state=excluded.state,
                note=excluded.note,checked_at=excluded.checked_at",
            params![id, host, site, state, note, now],
        )
        .map_err(|e| e.to_string())
    });
    if let Err(e) = saved {
        eprintln!("[eva] could not save the sign-in state of {host}: {e}");
    }
}

/// What a site showed this agent while it worked: a sign-in page, or that the sign-in works.
pub(crate) fn seen_at_work(db: &EvaDb, id: &str, host: &str, asks: bool) {
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    if asks {
        return remember(db, id, host, &format!("https://{host}/"), ASKS, "", &now);
    }
    let _ = db.open_conn().map(|c| {
        c.execute(
            "UPDATE agent_sign_ins SET state=?3,note='',checked_at=?4 WHERE dot_id=?1 AND host=?2 AND state<>?3",
            params![id, host, SIGNED_IN, now],
        )
    });
}

/// Every site this agent was meant to be signed in to, then the ones its routines read.
pub(super) fn known(db: &EvaDb, id: &str, window: bool) -> Vec<Value> {
    let read = |c: rusqlite::Connection| -> rusqlite::Result<Vec<Value>> {
        let mut found = c.prepare("SELECT site,host,state,note,checked_at FROM agent_sign_ins WHERE dot_id=?1 ORDER BY rowid")?;
        let rows = found.query_map([id], |r| {
            let state: String = r.get(2)?;
            // The window was closed and nobody has looked since.
            let state = if state == OPEN && !window { UNKNOWN.into() } else { state };
            Ok(json!({"site":r.get::<_, String>(0)?,"host":r.get::<_, String>(1)?,"state":state,
                "note":r.get::<_, String>(3)?,"checked_at":r.get::<_, String>(4)?}))
        })?;
        rows.collect()
    };
    let mut out = db.open_conn().ok().and_then(|c| read(c).ok()).unwrap_or_default();
    let routines = custom_routines::list_records(db).unwrap_or_default();
    for site in routines.iter().filter(|r| r.agent == id).flat_map(|r| &r.sites) {
        let site = Site::new(site);
        if out.iter().all(|row| row["host"] != site.host.as_str()) {
            out.push(site.row(NEW, "", ""));
        }
    }
    out
}

/// The sites a request names. Without any, those that still need a sign-in.
pub(super) fn wanted(db: &EvaDb, id: &str, named: &[String], window: bool) -> Result<Vec<Site>> {
    if named.len() > MAX_SITES {
        return Err("sites");
    }
    let sites: Vec<_> = if named.is_empty() {
        let rows = known(db, id, window);
        let open = |row: &&Value| row["state"] != SIGNED_IN && row["state"] != NEW;
        rows.iter().filter(open).filter_map(|row| row["site"].as_str()).take(MAX_SITES).map(Site::new).collect()
    } else {
        named.iter().map(|site| Site::new(site)).collect()
    };
    if !sites.is_empty() && sites.iter().all(|site| site.address.is_none()) {
        return Err("site");
    }
    Ok(sites)
}

/// The window shows these sites now.
pub(super) fn opened(db: &EvaDb, id: &str, sites: &[Site]) -> Vec<Value> {
    sites
        .iter()
        .map(|site| match site.address {
            Some(_) => site.save(db, id, OPEN, ""),
            None => site.row(REFUSED, explanation("site"), ""),
        })
        .collect()
}

/// Open each site in the agent's own browser and see whether it still asks for a sign-in.
pub(super) fn check(db: &EvaDb, id: &str, sites: &[Site], browser: &dyn Pages) -> Vec<Value> {
    let end = Instant::now() + TOTAL;
    sites
        .iter()
        .map(|site| {
            let Some(address) = &site.address else {
                return site.row(REFUSED, explanation("site"), "");
            };
            let (state, note) = match look(browser, address, end.min(Instant::now() + PATIENCE)) {
                Ok(page) => verdict(&site.host, &page),
                Err(why) => (UNKNOWN, why),
            };
            site.save(db, id, state, &note)
        })
        .collect()
}

/// The page of a site once it rests.
pub(crate) fn look(browser: &dyn Pages, address: &str, until: Instant) -> std::result::Result<Value, String> {
    browser.open(address)?;
    rest(browser, until)
}

/// The page that is open once it rests. Many sites move to their sign-in page a moment later.
pub(crate) fn rest(browser: &dyn Pages, until: Instant) -> std::result::Result<Value, String> {
    let (mut last, mut calm, mut page) = (Value::Null, 0, Err("The site did not answer in time.".to_owned()));
    while Instant::now() < until && calm < 2 {
        std::thread::sleep(TICK);
        let Some(now) = browser.read()? else { continue };
        let empty = now["text"].as_str().is_none_or(str::is_empty);
        let shape = json!([now["page"]["site"], now["login"], now["robot"]]);
        calm = if shape == last && !empty && now["loading"] != true { calm + 1 } else { 0 };
        last = shape;
        page = Ok(now);
    }
    page
}

/// What a page says about the sign-in. Eva never claims more than it saw.
pub(crate) fn verdict(asked: &str, page: &Value) -> (&'static str, String) {
    let text = |key: &str| page[key].as_str().unwrap_or("");
    let site = page["page"]["site"].as_str().unwrap_or("");
    let now = site_host(site).unwrap_or_default();
    if !text("robot").is_empty() {
        return (UNKNOWN, "It checks whether a person is here. Open it again and answer the check in the window.".into());
    }
    if now.is_empty() || text("text").is_empty() {
        return (UNKNOWN, "The page showed nothing to read.".into());
    }
    if sign_in_host(&now) && !sign_in_host(asked) || matches!(text("login"), "form" | "link") {
        return (ASKS, String::new());
    }
    let near = |a: &str, b: &str| a.ends_with(&format!(".{b}"));
    if !site_allowed(&[asked.to_owned()], site) && !near(&now, asked) && !near(asked, &now) {
        return (UNKNOWN, format!("It moved to {now} and showed no sign-in there."));
    }
    (SIGNED_IN, String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sign_in_window_opens_the_page_where_people_sign_in() {
        let open = |sites: &[&str]| doors(&sites.iter().map(|site| Site::new(site)).collect::<Vec<_>>());
        assert_eq!(
            open(&["mail.google.com", "app.example.com", "calendar.google.com", "slack.com", "localhost"]),
            [
                "https://accounts.google.com/ServiceLogin?continue=https%3A%2F%2Fmail.google.com%2F",
                "https://app.example.com/",
                "https://slack.com/signin",
            ],
            "one Google sign-in is for all of its sites"
        );
        let given = ["https://github.com/example/demo", "news.google.com", "mail.google.com.example.com"];
        assert_eq!(open(&given), ["https://github.com/example/demo", "https://news.google.com/", "https://mail.google.com.example.com/"]);
    }

    #[test]
    fn a_site_is_opened_as_a_public_https_address() {
        for (given, address) in [
            ("mail.example.com", "https://mail.example.com/"),
            (" https://example.com/inbox?view=all ", "https://example.com/inbox?view=all"),
            ("http://example.com/start", "https://example.com/start"),
        ] {
            assert_eq!(Site::new(given).address.as_deref(), Some(address), "{given}");
        }
        for given in [
            "", "Google", "localhost", "router.local", "192.0.2.10", "http://127.0.0.1:4310/", "https://example.com:8443/",
            "https://user:word@example.com/", "file:///etc/hosts", "javascript:alert(1)", "--remote-debugging-port=9222",
        ] {
            assert_eq!(Site::new(given).address, None, "{given}");
        }
    }

    #[test]
    fn signed_in_is_said_only_when_the_site_stayed_and_asked_for_nothing() {
        let page = |site: &str, login: &str, robot: &str, text: &str| json!({"page":{"site":site},"login":login,"robot":robot,"text":text});
        for (seen, state) in [
            (page("https://mail.example.com", "", "", "Inbox"), SIGNED_IN),
            (page("https://app.mail.example.com", "", "", "Inbox"), SIGNED_IN),
            (page("https://accounts.example.com", "", "", "Choose an account"), ASKS),
            (page("https://mail.example.com", "form", "", "Password"), ASKS),
            (page("https://www.example.com", "link", "", "Log in"), ASKS),
            (page("https://mail.example.com", "", "reCAPTCHA", "I'm not a robot"), UNKNOWN),
            (page("https://www.example.org", "", "", "Welcome"), UNKNOWN),
            (page("https://mail.example.com", "", "", ""), UNKNOWN),
            (page("", "", "", ""), UNKNOWN),
        ] {
            assert_eq!(verdict("mail.example.com", &seen).0, state, "{seen}");
        }
    }
}

//! The way back from the browser: a door on this computer alone, open for one sign-in.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use url::Url;

use crate::Trouble;

/// OpenAI lets only the port of this address change between two sign-ins.
pub(crate) const BACK: &str = "/auth/callback";
const LONGEST_HEAD: usize = 32 * 1024;
/// So many connections are read at the same time. A browser opens some that say nothing.
const MOST: usize = 16;

pub(crate) struct Door {
    listener: TcpListener,
    port: u16,
    manual: Option<mpsc::Receiver<Page>>,
}

/// What the browser brought, and the browser, which still waits for a page.
pub(crate) struct Page {
    browser: Option<TcpStream>,
    fields: BTreeMap<String, String>,
}

impl Door {
    pub(crate) fn open() -> Result<Self, Trouble> {
        let opened = TcpListener::bind(("127.0.0.1", 0)).and_then(|listener| {
            listener.set_nonblocking(true)?;
            Ok(Self { port: listener.local_addr()?.port(), listener, manual: None })
        });
        opened.map_err(|error| Trouble::Computer(format!("Eva could not open a port on this computer for the browser: {error}.")))
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn manual(&mut self) -> mpsc::SyncSender<Page> {
        let (send, receive) = mpsc::sync_channel(1);
        self.manual = Some(receive);
        send
    }

    /// The answer that belongs to `state`. Any other one changes nothing.
    pub(crate) fn wait(&self, state: &str, longest: Duration, stop: &AtomicBool) -> Result<Page, Trouble> {
        let (found, pages) = mpsc::channel::<Page>();
        let open = Arc::new(AtomicUsize::new(0));
        let end = Instant::now() + longest;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(Trouble::Stopped);
            }
            if Instant::now() >= end {
                return Err(Trouble::TooLate);
            }
            if let Some(page) = self.manual.as_ref().and_then(|inbox| inbox.try_recv().ok()) {
                if page.get("state") == Some(state) {
                    return Ok(page);
                }
            }
            while let Ok(mut page) = pages.try_recv() {
                if page.get("state") == Some(state) {
                    return Ok(page);
                }
                page.show("400 Bad Request", "This is not the sign-in that Eva waits for", "Go back to Eva and begin again.");
            }
            match self.listener.accept() {
                Ok((browser, _)) if open.fetch_add(1, Ordering::Relaxed) < MOST => {
                    let (found, open) = (found.clone(), Arc::clone(&open));
                    std::thread::spawn(move || {
                        if let Some(page) = Page::read(browser) {
                            let _ = found.send(page);
                        }
                        open.fetch_sub(1, Ordering::Relaxed);
                    });
                }
                Ok(_) => {
                    open.fetch_sub(1, Ordering::Relaxed);
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(30)),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

impl Page {
    /// Parse only data. Never make a connection to an address from the page.
    pub(crate) fn pasted(link: &str, back: &str) -> Option<Self> {
        let link = link.trim();
        if link.len() > LONGEST_HEAD || link.contains('#') || link.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return None;
        }
        let (destination, _) = link.split_once('?')?;
        if destination != back {
            return None;
        }
        let mut page = Self { browser: None, fields: BTreeMap::new() };
        page.parse(&Url::parse(link).ok()?).then_some(page)
    }

    fn parse(&mut self, asked: &Url) -> bool {
        asked.query_pairs().all(|(name, value)| {
            !value.chars().any(char::is_control) && self.fields.insert(name.into_owned(), value.into_owned()).is_none()
        })
    }

    fn read(mut browser: TcpStream) -> Option<Self> {
        browser.set_nonblocking(false).ok()?;
        browser.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        browser.set_write_timeout(Some(Duration::from_secs(5))).ok()?;
        let (mut head, mut part) = (Vec::new(), [0u8; 2048]);
        while !head.windows(4).any(|four| four == b"\r\n\r\n") {
            let read = browser.read(&mut part).ok().filter(|read| *read > 0)?;
            head.extend_from_slice(&part[..read]);
            if head.len() > LONGEST_HEAD {
                return None;
            }
        }
        let line = std::str::from_utf8(&head).ok()?.lines().next()?;
        let asked = line.strip_prefix("GET ").and_then(|rest| rest.split(' ').next()).filter(|asked| asked.starts_with('/'));
        let asked = asked.and_then(|asked| Url::parse(&format!("http://127.0.0.1{asked}")).ok());
        let mut page = Self { browser: Some(browser), fields: BTreeMap::new() };
        let Some(asked) = asked.filter(|asked| asked.path() == BACK) else {
            page.show("404 Not Found", "Nothing is here", "Go back to Eva.");
            return None;
        };
        if !page.parse(&asked) {
            page.show("400 Bad Request", "Eva could not read this answer", "Go back to Eva and begin again.");
            return None;
        }
        Some(page)
    }

    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.fields.get(name).map(String::as_str)
    }

    /// Tells the person how it ended.
    pub(crate) fn answer(&mut self, end: Result<(), &Trouble>) {
        match end {
            Ok(()) => self.show("200 OK", "You are signed in", "You can close this page and go back to Eva."),
            Err(trouble) => self.show("200 OK", "You are not signed in", &trouble.to_string()),
        }
    }

    fn show(&mut self, status: &str, title: &str, text: &str) {
        let Some(browser) = self.browser.as_mut() else { return };
        let html = format!(
            "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>Eva</title>\
             <style>body{{font:17px/1.5 system-ui,sans-serif;max-width:32rem;margin:20vh auto;padding:0 1.5rem;color-scheme:light dark}}</style>\
             <h1>{title}</h1><p>{text}</p></html>"
        );
        let _ = write!(
            browser,
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
             Referrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nConnection: close\r\n\r\n{html}",
            html.len()
        );
        let _ = browser.flush();
    }
}

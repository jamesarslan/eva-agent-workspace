//! OpenRouter's own sign-in for other programs: the person says yes on its page, and Eva gets a key
//! for that account. At another computer, or without a browser, the page shows a code to paste.

use super::{bad, key, one_of, Done, Place};
use crate::chat::commands::eva::{wait_and_stop, wait_or_leave};
use eva_plugins::openrouter::{Answer, Begun, NoKey, BACK, GOOD_FOR};
use eva_plugins::sign_ins::OPENROUTER;
use eva_tui::{Choice, Keys, Paint, Screen};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) fn run<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, code: bool) -> io::Result<Done> {
    if !key::here(place, OPENROUTER.address).is_empty() {
        return key::run(screen, place, Some(&OPENROUTER), None);
    }
    let rows = [("Sign in in the browser", "OpenRouter makes a key for Eva"), ("Paste a key", "one that you have already")];
    match if code { Some(0) } else { one_of(screen, "OpenRouter", &rows)? } {
        Some(0) => {}
        Some(_) => return key::run(screen, place, Some(&OPENROUTER), None),
        None => return Ok(Done::Back),
    }
    // Nobody signs in for a key that cannot be kept then.
    let Some(store) = key::store(screen, place)? else { return Ok(Done::Back) };
    let Some(begun) = Begun::new() else { return bad(screen, "This computer gave no random numbers. Try it again.") };
    let begun = Arc::new(begun);
    let back = if code || place.here.far() { None } else { TcpListener::bind("127.0.0.1:0").ok() };
    let back = back.and_then(|listener| {
        let port = listener.local_addr().ok()?.port();
        listener.set_nonblocking(true).ok()?;
        let page = begun.page(Some(&format!("http://localhost:{port}{BACK}")));
        place.here.open(&page).ok()?;
        Some((listener, port, page))
    });
    let answer = match back {
        Some((listener, port, page)) => {
            screen.say("Your browser shows the sign-in page of OpenRouter. Eva goes on here when you said yes there. Nothing opened? Open it yourself:", Paint::dim)?;
            screen.link(&page)?;
            screen.say(&format!("For a browser on another device: Esc, then {}", place.command("login openrouter code")), Paint::dim)?;
            let long = place.here.patience().min(GOOD_FOR);
            let again = place.command("login openrouter");
            let heard = wait_and_stop(screen, "Waiting for your browser", |stop| listen(&listener, port, &begun, stop, long, &again))?;
            match heard {
                Some(Ok(code)) => code,
                Some(Err(why)) => return bad(screen, &why),
                None => return bad(screen, STOPPED),
            }
        }
        None => {
            screen.say("Open this page on any device and say yes there. It shows a code then:", Paint::dim)?;
            screen.link(&begun.page(None))?;
            match screen.ask_secret("Paste the code of the page. It stays hidden.")? {
                Choice::Made(code) => code,
                _ => return bad(screen, STOPPED),
            }
        }
    };
    let here = Arc::clone(&place.here);
    let got = wait_or_leave(screen, "OpenRouter makes the key", move || here.exchange(&begun, &answer))?;
    let key = match got {
        Some(Ok(key)) => key,
        Some(Err(NoKey::Code)) => return bad(screen, &format!("OpenRouter does not take this code. It is good for ten minutes and once. {} begins again.", place.command("login openrouter"))),
        Some(Err(NoKey::Away)) => return bad(screen, "OpenRouter does not answer. Check your connection and try again. Nothing was kept."),
        None => {
            screen.say(&format!("{STOPPED} {UNUSED}"), Paint::warn)?;
            return Ok(Done::Stay);
        }
    };
    // The key is good, whatever becomes of the list. Without it `openrouter/auto` answers.
    let models = key::check(screen, place, &OPENROUTER, &key, "OpenRouter lists its models")?.and_then(Result::ok);
    let done = key::take(screen, place, &OPENROUTER, store, &key, models)?;
    if done == Done::Stay {
        screen.say(UNUSED, Paint::dim)?;
    }
    Ok(done)
}

const STOPPED: &str = "The sign-in was stopped. Nothing was kept.";
const UNUSED: &str = "When OpenRouter lists a key with the name Eva that nobody uses, you can delete it at https://openrouter.ai/settings/keys";

/// Wait until the browser brings the code. Whatever else asks here gets nothing.
fn listen(listener: &TcpListener, port: u16, begun: &Begun, stop: &AtomicBool, long: Duration, again: &str) -> Result<String, String> {
    let since = Instant::now();
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err(STOPPED.into());
        }
        if since.elapsed() > long {
            return Err(format!("Nobody said yes in time. Nothing was kept. {again} begins again."));
        }
        match listener.accept() {
            Ok((stream, _)) => match answer(stream, port, begun, stop) {
                Some(Answer::Code(code)) => return Ok(code),
                Some(Answer::No) => return Err("OpenRouter says that you said no. Nothing was kept.".into()),
                Some(Answer::Other) | None => {}
            },
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// How long one visitor may take. A slow one keeps neither Esc nor the browser waiting.
const VISIT: Duration = Duration::from_secs(2);

fn answer(mut stream: TcpStream, port: u16, begun: &Begun, stop: &AtomicBool) -> Option<Answer> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(50))).ok()?;
    stream.set_write_timeout(Some(VISIT)).ok()?;
    let since = Instant::now();
    let mut asked = Vec::new();
    let mut part = [0; 1024];
    while !asked.windows(4).any(|end| end == b"\r\n\r\n") {
        if asked.len() > 32 * 1024 || since.elapsed() > VISIT || stop.load(Ordering::SeqCst) {
            return None;
        }
        match stream.read(&mut part) {
            Ok(count @ 1..) => asked.extend_from_slice(&part[..count]),
            Err(why) if matches!(why.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            _ => return None,
        }
    }
    let asked = String::from_utf8_lossy(&asked);
    let mut lines = asked.lines();
    let path = lines.next()?.strip_prefix("GET ")?.split(' ').next()?;
    let host = lines.filter_map(|line| line.split_once(':')).find(|(name, _)| name.eq_ignore_ascii_case("host")).map(|(_, host)| host.trim());
    let ours = host.is_some_and(|host| host == format!("localhost:{port}") || host == format!("127.0.0.1:{port}"));
    let answer = if ours { begun.answer_in(path) } else { Answer::Other };
    let (status, words) = match answer {
        Answer::Code(_) => ("200 OK", "OpenRouter said yes. You can close this window and go back to Eva."),
        Answer::No => ("200 OK", "Nothing was changed. You can close this window and go back to Eva."),
        Answer::Other => ("404 Not Found", "Nothing is here."),
    };
    let page = format!("<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"light dark\"><title>Eva</title><body style=\"font:18px/1.6 system-ui;margin:20vh auto;max-width:32rem;padding:0 1.5rem\"><p>{words}</p></body></html>");
    let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
    Some(answer)
}

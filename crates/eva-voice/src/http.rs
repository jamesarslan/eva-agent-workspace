//! One request to a speech server. A request that nobody needs any more must end at once, and only
//! the owner of the connection can do that, so Eva speaks plain HTTP herself. Other addresses, such
//! as `https://`, go through ureq and end by themselves.
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::engine::{Stop, Trouble};

const CONNECT: Duration = Duration::from_secs(3);
/// An answer is text. More than this is none.
const MOST: u64 = 8 * 1024 * 1024;

/// What was asked for: the address, and the body with its kind for a request that sends one.
pub(crate) struct Request<'a> {
    pub url: String,
    pub body: Option<(String, &'a [u8])>,
}

pub(crate) struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Host with port, and path, of a plain address.
fn plain(url: &str) -> Option<(String, &str)> {
    let rest = url.strip_prefix("http://")?;
    let (host, path) = rest.find('/').map_or((rest, "/"), |at| rest.split_at(at));
    if host.contains('@') {
        return None;
    }
    let has_port = host.rsplit_once(':').is_some_and(|(_, port)| port.parse::<u16>().is_ok());
    Some((if has_port { host.into() } else { format!("{host}:80") }, path))
}

pub(crate) fn send(request: &Request<'_>, limit: Duration, stop: &Stop) -> Result<Answer, Trouble> {
    let answer = match plain(&request.url) {
        Some((host, path)) => over_tcp(&host, path, request, Instant::now() + limit, stop),
        None => by_ureq(request, limit),
    };
    if stop.is_stopped() { Err(Trouble::Stopped) } else { answer }
}

fn over_tcp(host: &str, path: &str, request: &Request<'_>, until: Instant, stop: &Stop) -> Result<Answer, Trouble> {
    let trouble = |e: std::io::Error| if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) { Trouble::Slow } else { Trouble::Away };
    let left = || until.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
    let mut addresses = host.to_socket_addrs().map_err(|_| Trouble::Away)?;
    let mut connection = addresses.find_map(|at| TcpStream::connect_timeout(&at, CONNECT.min(left())).ok()).ok_or(Trouble::Away)?;
    stop.holds(&connection);
    let _ = connection.set_nodelay(true);
    let _ = connection.set_write_timeout(Some(left()));
    let head = match &request.body {
        Some((kind, body)) => format!("POST {path} HTTP/1.0\r\nHost: {host}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n", body.len()),
        None => format!("GET {path} HTTP/1.0\r\nHost: {host}\r\n\r\n"),
    };
    connection.write_all(head.as_bytes()).map_err(trouble)?;
    if let Some((_, body)) = &request.body {
        connection.write_all(body).map_err(trouble)?;
    }
    let mut said = Vec::new();
    let mut piece = [0; 16 * 1024];
    // On Windows, shutdown on another handle closes our end for the server but
    // a receive already in progress can still wait for the server to close.
    #[cfg(windows)]
    connection.set_nonblocking(true).map_err(trouble)?;
    loop {
        #[cfg(windows)]
        if stop.is_stopped() {
            return Err(Trouble::Stopped);
        }
        #[cfg(not(windows))]
        connection.set_read_timeout(Some(left())).map_err(trouble)?;
        match connection.read(&mut piece) {
            Ok(0) => break,
            Ok(n) => said.extend_from_slice(&piece[..n]),
            #[cfg(windows)]
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                let remaining = until.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(Trouble::Slow);
                }
                std::thread::sleep(remaining.min(Duration::from_millis(20)));
                continue;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(trouble(e)),
        }
        if whole(&said) || said.len() as u64 > MOST {
            break;
        }
    }
    read(&said)
}

/// Where the head ends, and its lines.
fn head(said: &[u8]) -> Option<(usize, &str)> {
    let end = said.windows(4).position(|four| four == b"\r\n\r\n")?;
    Some((end + 4, std::str::from_utf8(&said[..end]).ok()?))
}

fn length(head: &str) -> Option<usize> {
    let mut lines = head.lines().filter_map(|line| line.split_once(':'));
    lines.find(|(name, _)| name.eq_ignore_ascii_case("content-length")).and_then(|(_, value)| value.trim().parse().ok())
}

fn whole(said: &[u8]) -> bool {
    head(said).is_some_and(|(at, head)| length(head).is_some_and(|length| said.len() >= at + length))
}

fn read(said: &[u8]) -> Result<Answer, Trouble> {
    let (at, head) = head(said).ok_or(Trouble::Away)?;
    let status = head.split(' ').nth(1).and_then(|status| status.parse().ok()).ok_or(Trouble::Unclear)?;
    let body = &said[at..];
    match length(head) {
        Some(length) if length > body.len() => Err(Trouble::Away),
        length => Ok(Answer { status, body: body[..length.unwrap_or(body.len())].to_vec() }),
    }
}

fn by_ureq(request: &Request<'_>, limit: Duration) -> Result<Answer, Trouble> {
    let agent = ureq::AgentBuilder::new().timeout_connect(CONNECT).timeout(limit).build();
    let answer = match &request.body {
        Some((kind, body)) => agent.post(&request.url).set("Content-Type", kind).send_bytes(body),
        None => agent.get(&request.url).call(),
    };
    let answer = match answer {
        Ok(answer) | Err(ureq::Error::Status(_, answer)) => answer,
        Err(ureq::Error::Transport(why)) => return Err(if why.to_string().contains("timed out") { Trouble::Slow } else { Trouble::Away }),
    };
    let status = answer.status();
    let mut body = Vec::new();
    answer.into_reader().take(MOST).read_to_end(&mut body).map_err(|_| Trouble::Away)?;
    Ok(Answer { status, body })
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::Arc;

    use super::*;

    /// A server that takes one connection, reads the request and does this with it.
    fn server(then: impl FnOnce(TcpStream) + Send + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            let _ = connection.read(&mut [0; 1024]);
            then(connection);
        });
        url
    }

    fn ask(url: String, limit: Duration) -> Result<(u16, Vec<u8>), Trouble> {
        send(&Request { url, body: None }, limit, &Stop::default()).map(|answer| (answer.status, answer.body))
    }

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn an_address_is_taken_apart() {
        assert_eq!(plain("http://192.0.2.10:4330/a/b"), Some(("192.0.2.10:4330".into(), "/a/b")));
        assert_eq!(plain("http://gpu-box"), Some(("gpu-box:80".into(), "/")));
        assert_eq!(plain("http://[::1]:9/x"), Some(("[::1]:9".into(), "/x")));
        assert_eq!((plain("https://example.com/x"), plain("http://user@example.com/x")), (None, None));
    }

    #[test]
    fn an_answer_is_whole_or_none() {
        let says = |text: &'static str| server(move |mut connection| connection.write_all(text.as_bytes()).unwrap());
        assert_eq!(ask(says("HTTP/1.1 503 Busy\r\ncontent-length: 2\r\n\r\nno"), LONG), Ok((503, b"no".to_vec())));
        assert_eq!(ask(says("HTTP/1.0 200 OK\r\n\r\nto the end"), LONG), Ok((200, b"to the end".to_vec())));
        assert_eq!(ask(says("HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\ncut"), LONG), Err(Trouble::Away));
        assert_eq!(ask(says(""), LONG), Err(Trouble::Away));
        assert_eq!(ask("http://127.0.0.1:9/x".into(), LONG), Err(Trouble::Away));
    }

    #[test]
    fn a_silent_server_is_slow() {
        let url = server(|connection| {
            std::thread::sleep(Duration::from_secs(2));
            drop(connection);
        });
        assert_eq!(ask(url, Duration::from_millis(100)), Err(Trouble::Slow));
    }

    #[test]
    fn a_stopped_request_ends_at_once_and_the_server_sees_it() {
        let (saw, seen) = std::sync::mpsc::channel();
        let url = server(move |mut connection| saw.send(connection.read(&mut [0; 8]).map_or(0, |n| n)).unwrap());
        let stop = Arc::new(Stop::default());
        let other = Arc::clone(&stop);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            other.stop();
        });
        let start = Instant::now();
        assert_eq!(send(&Request { url, body: None }, LONG, &stop).err(), Some(Trouble::Stopped));
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(seen.recv_timeout(Duration::from_secs(5)), Ok(0), "the connection is closed");
    }

    #[test]
    fn stopping_does_not_wait_for_the_server_to_close() {
        let (accepted, ready) = std::sync::mpsc::channel();
        let url = server(move |connection| accepted.send(connection).unwrap());
        let stop = Arc::new(Stop::default());
        let other = Arc::clone(&stop);
        let (finished, result) = std::sync::mpsc::channel();
        let client = std::thread::spawn(move || {
            let _ = finished.send(send(&Request { url, body: None }, LONG, &other).err());
        });
        let peer = ready.recv_timeout(Duration::from_secs(5)).unwrap();
        stop.stop();
        // Keep the connection open until the client has returned on its own.
        let answer = result.recv_timeout(Duration::from_secs(5));
        drop(peer);
        client.join().unwrap();
        assert_eq!(answer, Ok(Some(Trouble::Stopped)));
    }
}

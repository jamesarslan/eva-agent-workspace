//! The other side of [`crate::whisper`]: one request of a speech server, read and answered.
use std::io::{Read, Write};
use std::net::TcpStream;

use serde_json::Value;

/// More than any piece of sound that Eva sends.
const MOST: usize = 4 * 1024 * 1024;

/// The path and the body of one request, or nothing when it is not whole.
pub fn request(connection: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let (mut said, mut piece) = (Vec::new(), [0; 16 * 1024]);
    let end = loop {
        match connection.read(&mut piece).ok()? {
            0 => return None,
            n => said.extend_from_slice(&piece[..n]),
        }
        if let Some(at) = find(&said, b"\r\n\r\n") {
            break at + 4;
        }
        if said.len() > MOST {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&said[..end]).into_owned();
    let length = |line: &str| line.split_once(':').filter(|(name, _)| name.eq_ignore_ascii_case("content-length")).and_then(|(_, n)| n.trim().parse().ok());
    let length = head.lines().find_map(length).unwrap_or(0);
    if length > MOST {
        return None;
    }
    let mut body = said.split_off(end);
    while body.len() < length {
        match connection.read(&mut piece).ok()? {
            0 => return None,
            n => body.extend_from_slice(&piece[..n]),
        }
    }
    Some((head.split(' ').nth(1)?.to_string(), body))
}

/// Say this and end the connection.
pub fn answer(connection: &mut TcpStream, status: u16, said: &Value) {
    let said = said.to_string();
    let head = format!("HTTP/1.1 {status} .\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", said.len());
    let _ = connection.write_all((head + &said).as_bytes());
}

/// Nobody waits for the answer any more. Only for a connection whose request is read.
pub fn is_gone(connection: &TcpStream) -> bool {
    let _ = connection.set_nonblocking(true);
    let gone = matches!(connection.peek(&mut [0]), Ok(0));
    let _ = connection.set_nonblocking(false);
    gone
}

fn find(all: &[u8], part: &[u8]) -> Option<usize> {
    all.windows(part.len()).position(|here| here == part)
}

/// The fields of a form, with the name of the file as `file`, and the file in it.
pub fn form(body: &[u8]) -> (Vec<(String, String)>, Vec<u8>) {
    let (mut fields, mut sound) = (Vec::new(), Vec::new());
    let Some(line) = find(body, b"\r\n") else { return (fields, sound) };
    let edge = [b"\r\n", &body[..line]].concat();
    let mut rest = &body[line..];
    while let Some(end) = find(rest, &edge) {
        let part = &rest[..end];
        rest = &rest[end + edge.len()..];
        let Some(at) = find(part, b"\r\n\r\n") else { continue };
        let (head, value) = (String::from_utf8_lossy(&part[..at]).into_owned(), &part[at + 4..]);
        let of = |key: &str| head.split(&format!("{key}=\"")).nth(1).and_then(|rest| rest.split('"').next()).map(str::to_string);
        match (of("; name"), of("filename")) {
            (Some(name), Some(file)) => {
                sound = value.to_vec();
                fields.push((name, file));
            }
            (Some(name), None) => fields.push((name, String::from_utf8_lossy(value).into_owned())),
            _ => {}
        }
    }
    (fields, sound)
}

#[cfg(test)]
mod tests {
    use std::net::{Shutdown, TcpListener};

    use super::*;

    fn pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let from = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (from, listener.accept().unwrap().0)
    }

    #[test]
    fn a_request_is_whole_or_none_and_never_too_long() {
        let ask = |said: &str| {
            let (mut from, mut at) = pair();
            from.write_all(said.as_bytes()).unwrap();
            from.shutdown(Shutdown::Write).unwrap();
            request(&mut at)
        };
        assert_eq!(ask("POST /a/B HTTP/1.0\r\ncontent-LENGTH: 3\r\n\r\nabc"), Some(("/a/B".into(), b"abc".to_vec())));
        assert_eq!(ask("GET /health HTTP/1.0\r\n\r\n"), Some(("/health".into(), Vec::new())));
        assert_eq!(ask("POST / HTTP/1.0\r\nContent-Length: 9\r\n\r\ncut"), None);
        assert_eq!(ask("POST / HTTP/1.0\r\nContent-Length: 99999999\r\n\r\nabc"), None);
        assert_eq!(ask(""), None);
    }

    #[test]
    fn it_sees_that_nobody_waits_any_more() {
        let (from, mut at) = pair();
        assert!(!is_gone(&at));
        let mut from = from;
        answer(&mut at, 200, &serde_json::json!({"status": "ok"}));
        drop(at);
        let mut said = String::new();
        from.read_to_string(&mut said).unwrap();
        assert!(said.starts_with("HTTP/1.1 200 ") && said.ends_with("\r\n\r\n{\"status\":\"ok\"}"), "{said}");
        let (from, at) = pair();
        drop(from);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !is_gone(&at) {
            assert!(std::time::Instant::now() < until);
            std::thread::yield_now();
        }
    }
}

//! Sends one request and hands on the events of its answer, from a thread of its own: reading can
//! block for as long as a model thinks, and a person must be able to stop at any moment.

use std::io::{BufRead, BufReader, Read};
use std::sync::mpsc;
use std::time::Duration;

use eva_harness::model::asked_wait;
use eva_harness::line::{Line, Listening, StreamAgent};
use eva_harness::{sent, transport_error, HarnessError};

/// No event of either service comes near this. The last one of OpenAI repeats the whole answer.
const LONGEST_LINE: u64 = 64 * 1024 * 1024;

pub(crate) enum Item {
    /// The service is still there.
    Alive,
    /// The data of one event.
    Event(String),
    /// The service refused the request.
    Refused { status: u16, wait: Option<Duration>, body: String },
    /// No answer came at all.
    Unreached(HarnessError),
    /// The answer broke off here, or ended.
    Ended(Option<std::io::Error>),
}

pub(crate) struct Request {
    pub agent: StreamAgent,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

/// Begins the request. It ends once `Listening` is dropped.
pub(crate) fn begin(request: Request) -> (mpsc::Receiver<Item>, Listening) {
    let listening = Listening::default();
    let line = listening.line();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        // Nobody ends the connection any more once this is over.
        let last = line.during(|| run(request, &line, &tx));
        // Nobody listens any more after a stop, and then nobody needs an answer.
        let _ = tx.send(last);
    });
    (rx, listening)
}

/// The last thing to say about the request.
fn run(request: Request, line: &Line, tx: &mpsc::Sender<Item>) -> Item {
    let post = request.agent.post(&request.url).set("Content-Type", "application/json").set("Accept", "text/event-stream");
    let post = request.headers.iter().fold(post, |post, (name, value)| post.set(name, value));
    // The request can be large and the answer slow: nothing of it stays here once it is sent.
    let post = post.set("Content-Length", &request.body.len().to_string());
    match sent(|| post.send(std::io::Cursor::new(request.body))) {
        Ok(response) if (300..400).contains(&response.status()) => {
            let status = response.status();
            Item::Unreached(HarnessError::Model(format!("model server returned redirect HTTP {status}; redirects are not followed")))
        }
        Ok(response) => Item::Ended(events(response.into_reader(), line, tx).err()),
        Err(ureq::Error::Status(status, response)) => {
            let wait = asked_wait(&response);
            Item::Refused { status, wait, body: response.into_string().unwrap_or_default() }
        }
        Err(ureq::Error::Transport(error)) => Item::Unreached(transport_error(&error, &request.url)),
    }
}

/// Reads events in the way the standard for them says: the lines `data:` up to an empty line.
fn events(from: impl Read, connection: &Line, tx: &mpsc::Sender<Item>) -> std::io::Result<()> {
    let mut from = BufReader::new(from);
    let (mut line, mut data) = (Vec::new(), String::new());
    loop {
        line.clear();
        let read = from.by_ref().take(LONGEST_LINE).read_until(b'\n', &mut line)?;
        if connection.is_stopped() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches(['\r', '\n']);
        if text.is_empty() && !data.is_empty() {
            let _ = tx.send(Item::Event(std::mem::take(&mut data)));
        } else if read > 0 {
            let _ = tx.send(Item::Alive);
        }
        if read == 0 {
            return Ok(());
        }
        if let Some(part) = text.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(part.strip_prefix(' ').unwrap_or(part));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_read_by_their_data() {
        let (tx, rx) = mpsc::channel();
        let raw = ": hello\nevent: ping\ndata: {\"type\": \"ping\"}\n\nevent: x\r\ndata:{\"a\":\r\ndata: 1}\r\n\r\n\n\ndata: last";
        events(raw.as_bytes(), &Line::default(), &tx).unwrap();
        drop(tx);
        let seen: Vec<String> = rx.iter().filter_map(|item| match item {
            Item::Event(data) => Some(data),
            _ => None,
        }).collect();
        assert_eq!(seen, ["{\"type\": \"ping\"}", "{\"a\":\n1}", "last"]);
    }
}
